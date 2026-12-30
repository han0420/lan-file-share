const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const path = require('node:path');

const root = path.join(__dirname, '..');
const html = fs.readFileSync(path.join(root, 'public/agent.html'), 'utf8');
const source = fs.readFileSync(path.join(root, 'public/agent.js'), 'utf8');
const indexHtml = fs.readFileSync(path.join(root, 'public/index.html'), 'utf8');
const manageHtml = fs.readFileSync(path.join(root, 'public/manage.html'), 'utf8');
const appSource = fs.readFileSync(path.join(root, 'public/app.js'), 'utf8');
const manageSource = fs.readFileSync(path.join(root, 'public/manage.js'), 'utf8');
const siteCss = fs.readFileSync(path.join(root, 'public/style.css'), 'utf8');
const agentCss = fs.readFileSync(path.join(root, 'public/agent.css'), 'utf8');

function functionSource(name) {
  const start = source.indexOf(`function ${name}(`);
  assert.notEqual(start, -1, `${name} exists`);
  let brace = source.indexOf('{', start), depth = 0, quote = '', escaped = false;
  for (let i = brace; i < source.length; i++) {
    const c = source[i];
    if (quote) { if (escaped) escaped = false; else if (c === '\\') escaped = true; else if (c === quote) quote = ''; continue; }
    if (c === '"' || c === "'" || c === '`') { quote = c; continue; }
    if (c === '{') depth++;
    if (c === '}' && --depth === 0) return source.slice(start, i + 1);
  }
  throw new Error(`unclosed ${name}`);
}

function runPrompt(name, args, globals) {
  return vm.runInNewContext(`${functionSource(name)}; ${name}(...__args)`, { ...globals, __args: args });
}

test('entry page exposes only administrator credential access', () => {
  assert.match(html, /id="connect"/);
  assert.match(html, /id="admin-file"/);
  assert.doesNotMatch(html, /id="claim"|data-mode="join"|data-mode="resume"/);
  assert.doesNotMatch(source, /api\("claim"|api\("invitations\/preview"/);
});

test('private-site pages expose POST logout while LAN styles keep it hidden', () => {
  for (const page of [indexHtml, manageHtml, html]) {
    assert.match(page, /<form class="site-logout" action="\/auth\/logout" method="post">/);
    assert.match(page, /退出站点/);
  }
  assert.match(siteCss, /body\[data-private-site="true"\] \.site-logout/);
  assert.match(agentCss, /body\[data-private-site="true"\] \.site-logout/);
  assert.match(siteCss, /\.site-logout \{ display: none; margin: 0; \}/);
  assert.match(agentCss, /\.site-logout \{ display: none; margin: 0; \}/);
});

test('cloud site navigation shows file management and the current site origin', () => {
  assert.match(indexHtml, /id="manage-link"/);
  assert.match(appSource, /document\.body\.dataset\.privateSite === "true"/);
  assert.match(appSource, /manageLink\.textContent = "文件管理 ↗"/);
  assert.match(html, /class="file-link site-manage-link"/);
  assert.match(agentCss, /body\[data-private-site="true"\] \.site-manage-link/);
  assert.match(manageSource, /link\.href = location\.origin/);
  assert.match(manageSource, /已登录用户可通过此站点地址访问共享文件/);
});

test('saved non-admin session is not automatically entered into management', () => {
  assert.match(source, /identity\.role\s*!==\s*"admin"/);
});

test('onboarding prompt is short, contains no invitation, and states HTTP onboarding and action flow', () => {
  const prompt = runPrompt('onboardingPrompt', [], { state: { origin: 'http://lan' } });
  assert.doesNotMatch(prompt, /邀请码|[A-Za-z0-9_-]{24,}/i);
  assert.match(prompt, /GET \/agent\/doc/);
  assert.match(prompt, /GET \/api\/agent\/me/);
  assert.match(prompt, /GET \/api\/agent\/next/);
  assert.match(prompt, /POST \/api\/agent\/action/);
});

test('ended task prompt is read-only and paused or archived task is not executable', () => {
  const prompt = runPrompt('taskContextPrompt', [{ id: 't', title: 'done', status: 'done', round: 1, reviewers: [], owner: 'worker-1' }], {
    isLongTask: () => false, taskStatusName: () => '已完成', seatName: (s) => s,
    state: { origin: 'http://lan', work: { name: 'W', id: 'w', archived: false } },
  });
  assert.match(prompt, /只读交付摘要/);
  assert.doesNotMatch(prompt, /请接手当前/);
});

test('relay creation puts routine settings away, and the management screen never offers a raw checkpoint', () => {
  const create = html.split('id="create-long-task"')[1].split('</form>')[0];
  assert.match(create, /name="brief"[^>]*required/);
  assert.match(create, /<details[\s\S]*name="checkpointIntervalMin"[\s\S]*<\/details>/);
  assert.match(create, /type="file"[^>]*multiple/);
  assert.doesNotMatch(source, /relayCheckpointTemplate|takeRelay\(|wrapupRelay\(|蓄力包（JSON）/);
});

test('human-readable state distinguishes outage, delayed progress, blocking and delivery', () => {
  const status = (task) => runPrompt('relayStatus', [task], {});
  const active = { status: 'in_progress', relay:{holder:'worker-1',state:'running'}, checklist:{total:3,completed:2} };
  assert.equal(status(active), '执行中');
  assert.equal(status({...active, relay:{...active.relay,checkpointDue:true}}), '进度待更新');
  assert.equal(status({...active, relay:{state:'orphaned'}}), '可接手');
  assert.equal(status({...active, status:'blocked'}), '遇到阻碍');
  assert.equal(status({...active, status:'done'}), '已完成');
  assert.equal(status({...active, checklist:{total:3,completed:3}}), '待交付');
  assert.equal(status({...active, relay:{state:'handoff'}}), '待接手');
});

test('copied instructions contain a usable base URL and never ask a new model to replace progress', () => {
  const state = { origin:'http://lan:8766', work:{name:'校对',id:'w',mode:'long_task',archived:false} };
  const onboarding = runPrompt('onboardingPrompt', [], {state});
  assert.match(onboarding, /http:\/\/lan:8766\/agent\/doc/);
  const context = runPrompt('taskContextPrompt', [{id:'t',title:'整理',status:'in_progress',relay:{},checklist:{currentId:'T02'}}], {
    state,isLongTask:()=>true, taskStatusName:()=> '进行中', seatName:(s)=>s, onboardingPrompt:()=>onboarding,
  });
  assert.match(context, /\/api\/agent\/next/);
  assert.doesNotMatch(context, /checkpoint|wrapup|管理员密钥|直接 done|直接完成/);
  const ended = runPrompt('taskContextPrompt', [{id:'t',title:'整理',status:'done',relay:{},checklist:{report:'已交付'}}], {
    state,isLongTask:()=>true, taskStatusName:()=> '已完成',seatName:(s)=>s,onboardingPrompt:()=>onboarding,
  });
  assert.doesNotMatch(ended,/等待接棒|首次建立|持续回报|接手当前|\/action/);
});

test('summary for a human omits raw HTTP headers and does not revive old work', () => {
  const data={name:'核对',brief:'按原表核对',status:'in_progress',current:{id:'T02',title:'核对金额',result:'已做一半',next:'从第 53 笔开始',acceptance:'有凭证'},
    relay:{holder:'worker-1',holderName:'甲'},checklist:{total:2,completed:1,items:[]},files:[{name:'核对.csv',sha256:'a'.repeat(64),path:'/api/agent/files/download?name=...'}]};
  const view=runPrompt('humanHandoff',[data],{time:()=>'',relayStatus:()=> '执行中'});
  assert.match(view,/从第 53 笔开始/);
  assert.match(view,/核对.csv/);
  assert.doesNotMatch(view,/\/api\/agent|a{64}|Bearer/);
  const done=runPrompt('humanHandoff',[{...data,status:'done',report:'核对结果完成',current:null}],{time:()=>'',relayStatus:()=> '已完成'});
  assert.match(done,/核对结果完成/);
  assert.doesNotMatch(done,/下一步|请接手|从第 53/);
});

test('human receives both overdue-progress and timing information when the worker disconnects', () => {
  const notice = (relay) => runPrompt('relayNotice',[relay],{time:()=>'14:30'});
  const relay = {holder:'worker-1',online:false,checkpointDue:true,leaseUntil:'deadline',windowEndingSoon:true};
  assert.match(notice(relay),/进度/);
  assert.match(notice(relay),/14:30/);
  assert.match(notice(relay),/预计可用时长/);
  assert.match(notice({...relay,state:'orphaned'}),/可以接手/);
  assert.equal(notice({state:'handoff'}),'');
});

test('the long task chat guide points to the checklist rather than a decision seat', () => {
  const guide=runPrompt('chatGuidance',[true],{});
  assert.match(guide,/清单/);
  assert.doesNotMatch(guide,/决策/);
});

test('shared chat and task controls do not promise automatic AI execution or a decision role', () => {
  const common=html.split('id="chat-form"')[1].split('</form>')[0];
  assert.doesNotMatch(common, /决策 AI|@decision/);
  assert.doesNotMatch(source, /所有 AI 席位会收到|各 AI 席位会收到/);
  assert.match(html, /当前步骤|下一步/);
});

test('the copyable instructions cover the full plan, binary upload and explicit release', () => {
  const value=runPrompt('onboardingPrompt',[],{state:{origin:'http://lan'}});
  for (const term of ['整个任务','下一位','立即执行','PUT /api/agent/files?name=','application/octet-stream','file.name','finish_item_and_handoff','relay.holder']) {
    assert.ok(value.includes(term),term);
  }
  assert.ok(value.length<750);
});

test('the first worker can explicitly start when claiming and the optional second worker only takes with permission',()=>{
  const prompt=runPrompt('onboardingPrompt',[],{state:{origin:'http://lan'}});
  assert.match(prompt,/"start":true/);
  assert.match(prompt,/take.*取得执行权/);
});

function relayFixture(overrides={}) {
  const work={mode:'long_task',id:'8c6b93ee-286c-410f-80f8-2002e15ff51e',longTaskId:'8fffedfa-837a-4390-9b9d-85a71ecddb11',
    name:'PRIVATE_WORK',brief:'PRIVATE_BRIEF',archived:false};
  const task={id:work.longTaskId,workId:work.id,title:'PRIVATE_TITLE',status:'pending',
    relay:{leg:0,holder:null},checklist:{items:[],completed:0,total:0,report:'PRIVATE_REPORT'},...overrides};
  return {work,detail:task,origin:'http://192.168.1.9:8766',invite:'SECRET_INVITE',token:'SECRET_ADMIN'};
}

function relayText(state,role) {
  return runPrompt('relayPrompt',[state.detail,role],{state});
}

test('first and successor texts are short, immediately usable and scoped without copying private context',()=>{
  const state=relayFixture();
  const first=relayText(state,'first'), next=relayText(state,'resume');
  assert.notEqual(first,next);
  for(const text of [first,next]) {
    assert.ok(text.length < 980, 'avoid a second manual in the prompt: '+text.length);
    for(const term of [state.origin+'/agent/doc',state.work.id,state.detail.id,'HTTP','/api/agent/invitations/preview','/api/agent/claim',
      'Authorization: Bearer','GET /api/agent/me','GET /api/agent/next','nextAction','alternatives','body','POST /api/agent/action',
      'result','save_progress','nextReportBy','PUT /api/agent/files?name=','file.name','files','block','finish_item_and_handoff',
      'relay.holder','finish','done','report','409']) assert.ok(text.includes(term),term);
    assert.doesNotMatch(text,/PRIVATE_|SECRET_|#manage|\badmin\b|\bworker-1\b/);
    assert.match(text,/已有.*跳过/);
    assert.match(text,/null.*停/);
  }
  assert.match(first,/第一位/);
  assert.match(first,/"start":true/);
  assert.match(first,/create_plan.*(整个任务|全程|全部)/);
  assert.match(first,/title.*acceptance/);
  assert.match(first,/立即执行/);
  assert.match(next,/接手/);
  assert.doesNotMatch(next,/"start":true/);
  for (const term of ['current','lastHandoff','lastProgress','take','note','核对','不重建','不重做']) assert.ok(next.includes(term),term);
});

test('recommendation follows execution history even before the previous AI wrote a plan',()=>{
  const which=(state)=>runPrompt('relayPromptRole',[state.detail],{state});
  assert.equal(which(relayFixture()),'first');
  assert.equal(which(relayFixture({relay:{leg:1,holder:null}})),'resume');
  assert.equal(which(relayFixture({status:'blocked'})),'resume');
  assert.equal(which(relayFixture({checklist:{completed:2,total:2,items:[]}})),'resume');
  assert.equal(which(relayFixture({checklist:{imported:true,total:2,completed:0}})),'resume');
  const manual=relayFixture({checklist:{total:1,completed:0,items:[{status:'todo'}]}});
  assert.equal(which(manual),'first');
  assert.match(relayText(manual,'first'),/已有清单/);
});

test('work selection, paused, ended or archived states cannot issue active prompts',()=>{
  const frozen=['done','paused','closed','failed'].map(status=>relayFixture({status}));
  const archived=relayFixture(); archived.work.archived=true;
  const collab=relayFixture(); collab.work.mode='collab';
  for(const state of [...frozen,archived,collab,relayFixture({workId:'other'}),relayFixture({id:'stale'}),relayFixture({relay:null})]) {
    for(const role of ['first','resume']) assert.equal(relayText(state,role),'');
  }
  assert.equal(relayText(relayFixture(),'unsupported'),'');
});

test('the checklist, invitation and documentation share one-click role buttons with separate invitation copy',()=>{
  assert.match(functionSource('renderRelayTask'),/relayPromptBar\(task/);
  assert.doesNotMatch(functionSource('renderRelayTask'),/复制接入说明/);
  assert.match(functionSource('inviteFor'),/relayPromptBar\(/);
  assert.match(functionSource('openDoc'),/relayPromptBar\(/);
  assert.match(html,/id="copy-invite"/);
  assert.match(html,/id="relay-prompt-text"[^>]+readonly/);
  assert.match(source,/复制首位 AI 提示词/);
  assert.match(source,/复制接力 AI 提示词/);
  assert.doesNotMatch(functionSource('relayPrompt'),/state\.(token|invite)|\.brief\b|\.report\b|\.title\b/);
});

test('start reporting is a separate action before work in both prompts and final delivery requires rechecking',()=>{
  for (const role of ['first','resume']) {
    const p=relayText(relayFixture(),role);
    assert.match(p,/先用 save_progress 报开工.*成功.*(动手|执行)/);
    assert.match(p,/进展.*耗时/);
    assert.match(p,/复核.*finish.*report/);
    assert.match(p,/额度|限额/);
  }
});

test('the new AI first checks the directory at invitation preview, then the task after joining',()=>{
  for (const role of ['first','resume']) {
    const p=relayText(relayFixture(),role);
    assert.match(p,/invitations\/preview.*work\.id=/);
    assert.match(p,/GET \/api\/agent\/next.*taskId=/);
    assert.ok(p.indexOf('taskId=')>p.indexOf('POST /api/agent/claim'));
  }
});

test('HTTP clipboard fallback keeps all prompt lines, restores focus and offers full text on denial',async()=>{
  const prompt=relayText(relayFixture(),'resume');
  for(const mode of ['navigator','legacy','manual']) {
    let saved='',selected='',fallback=0,restored=false,removed=false;
    const node={focus(){},select(){selected=this.value},remove(){removed=true}};
    const context={navigator:mode==='navigator'?{clipboard:{async writeText(s){saved=s}}}:{},
      feedbackContainer:()=>({append(){}}),el:()=>node,
      document:{activeElement:{focus(){restored=true}},execCommand(command){assert.equal(command,'copy');if(mode==='legacy')saved=selected;return mode==='legacy'}},
      prompt,notify(){},fallback(){fallback++}};
    await vm.runInNewContext('async '+functionSource('copy')+';copy(prompt,"提示词",fallback)',context);
    assert.equal(saved,mode==='manual'?'':prompt);
    assert.equal(fallback,mode==='manual'?1:0);
    assert.equal(removed,mode!=='navigator');
    assert.equal(restored,mode!=='navigator');
  }
});

test('collab prompt branches by mode and states authorized dispatch without take or chat confirm', () => {
  const state = { origin: 'http://lan:8766', work: { name: '协作', id: 'w', mode: 'collab', archived: false } };
  const prompt = runPrompt('collabPrompt', [], { state });
  for (const term of [
    'http://lan:8766/agent/doc', 'GET /agent/doc', '/api/agent/next', '/api/agent/tasks/update', 'progress',
    'dependsOn', 'waiting', 'todos', '不需要', '不会启动模型', 'intent=ask',
  ]) assert.ok(prompt.includes(term), term);
  assert.doesNotMatch(prompt, /邀请码|[A-Za-z0-9_-]{24,}/i);
  const work = runPrompt('workContextPrompt', [], {
    state, isLongTask: () => false, taskContextPrompt: () => '', onboardingPrompt: () => 'RELAY_ONLY', collabPrompt: () => prompt,
  });
  assert.match(work, /目标目录为「协作」/);
  assert.ok(work.includes('dependsOn'));
  assert.doesNotMatch(work, /RELAY_ONLY/);
});

test('collab task prompt never asks for take and explains rework rounds', () => {
  const state = { origin: 'http://lan:8766', work: { name: '协作', id: 'w', mode: 'collab', archived: false } };
  const prompt = runPrompt('collabPrompt', [], { state });
  const task = { id: 't', title: '任务', status: 'in_progress', round: 2, reviewers: [], owner: 'worker-1' };
  const context = runPrompt('taskContextPrompt', [task], {
    state, isLongTask: () => false, taskStatusName: () => '进行中', seatName: (s) => s,
    onboardingPrompt: () => 'RELAY_ONLY', collabPrompt: () => prompt,
  });
  assert.ok(context.includes('dependsOn'));
  assert.match(context, /退回.*轮次加 1/);
  assert.doesNotMatch(context, /RELAY_ONLY|POST \/api\/agent\/action/);
});

test('collab todo helpers distinguish assigned, started and waiting states', () => {
  const todoNames = { execute: '待执行', review: '待我评审', decide: '待我裁决', material: '待补资料' };
  const waitingNames = { dependency: '等待前置' };
  assert.equal(runPrompt('todoLabel', [{ state: 'assigned' }, 'execute'], { todoNames }), '待开工');
  assert.equal(runPrompt('todoLabel', [{ state: 'in_progress' }, 'execute'], { todoNames }), '待续做');
  assert.equal(runPrompt('todoLabel', [{ state: 'pending_reply' }, 'material'], { todoNames }), '待补资料');
  assert.equal(runPrompt('collabStateName', [{ state: 'waiting_dependency' }], { statusNames: {} }), '等待前置');
  assert.match(runPrompt('collabWaitingText', [{ reason: 'dependency', detail: '等待前置任务满足' }], { waitingNames }), /等待前置.*等待前置任务满足/);
  assert.deepEqual(runPrompt('collabTodos', [{ todos: ['material', 'execute'], todo: 'material' }], {}), ['material', 'execute']);
});

test('collab chat guidance separates admin intents from ordinary dispatch', () => {
  const guide = runPrompt('chatGuidance', [false], {});
  assert.match(guide, /仅限人工管理员/);
  assert.match(guide, /不需要聊天确认/);
  assert.match(guide, /不会启动 AI/);
});

function urlGlobals(href, state = null) {
  const url = new URL(href);
  const location = {
    href: url.href, pathname: url.pathname, search: url.search, hash: url.hash,
  };
  const calls = [];
  const history = {
    state,
    pushState(next, _title, target) {
      calls.push({ kind: 'push', state: next, target });
      const moved = new URL(target, url.origin + url.pathname);
      location.href = moved.href; location.pathname = moved.pathname; location.search = moved.search; location.hash = moved.hash;
      this.state = next;
    },
    replaceState(next, _title, target) {
      calls.push({ kind: 'replace', state: next, target });
      const moved = new URL(target, url.origin + url.pathname);
      location.href = moved.href; location.pathname = moved.pathname; location.search = moved.search; location.hash = moved.hash;
      this.state = next;
    },
  };
  return { location, history, calls, URL };
}
function runWith(names, body, globals) {
  const source = names.map((name) => functionSource(name)).join('\n') + '\n' + body;
  return vm.runInNewContext(source, globals);
}
const plain = (value) => JSON.parse(JSON.stringify(value));

test('workId URL parser accepts one real id, preserves other params and hash, rejects malformed ids', () => {
  let g = urlGlobals('http://lan:8766/agent#manage');
  assert.deepEqual(plain(runWith(['readWorkUrl'], 'readWorkUrl()', g)), { specified: false, id: null, valid: true });
  g = urlGlobals('http://lan:8766/agent?foo=1&workId=w-1#manage');
  assert.deepEqual(plain(runWith(['readWorkUrl'], 'readWorkUrl()', g)), { specified: true, id: 'w-1', valid: true });
  assert.equal(runWith(['workHistoryUrl'], 'workHistoryUrl("w-2")', g), '/agent?foo=1&workId=w-2#manage');
  g = urlGlobals('http://lan:8766/agent?foo=1#manage');
  assert.equal(runWith(['workHistoryUrl'], 'workHistoryUrl("w-1")', g), '/agent?foo=1&workId=w-1#manage');
  assert.equal(runWith(['workHistoryUrl'], 'workHistoryUrl(null)', g), '/agent?foo=1#manage');
  g = urlGlobals('http://lan:8766/agent?workId=');
  assert.deepEqual(plain(runWith(['readWorkUrl'], 'readWorkUrl()', g)), { specified: true, id: null, valid: false });
  g = urlGlobals('http://lan:8766/agent?workId=a&workId=b');
  assert.deepEqual(plain(runWith(['readWorkUrl'], 'readWorkUrl()', g)), { specified: true, id: null, valid: false });
});

test('workUrl writes use replaceState for old links and pushState for manual switches without duplicates', () => {
  const works = [{ id: 'w1', archived: false }, { id: 'w2', archived: false }, { id: 'w3', archived: true }];
  const resolve = (href, fallback) => plain(runWith(
    ['readWorkUrl', 'resolveWorkSelection'],
    `resolveWorkSelection(__works, __fallback)`,
    { ...urlGlobals(href), __works: works, __fallback: fallback },
  ));
  assert.equal(resolve('http://lan/agent?workId=w2', 'w1').work.id, 'w2');
  assert.equal(resolve('http://lan/agent', 'w3').work.id, 'w3');
  assert.equal(resolve('http://lan/agent', 'missing').work.id, 'w1');
  assert.equal(resolve('http://lan/agent', null).work.id, 'w1');
  const unknown = resolve('http://lan/agent?workId=gone', 'w1');
  assert.match(unknown.error.message, /gone/);
  assert.match(unknown.error.message, /无权/);
  const malformed = resolve('http://lan/agent?workId=a&workId=b', 'w1');
  assert.match(malformed.error.message, /无效/);
  assert.equal(plain(runWith(
    ['readWorkUrl', 'resolveWorkSelection'], 'resolveWorkSelection([], null)', urlGlobals('http://lan/agent'),
  )).work, null);

  const write = (g, id, opts) => runWith(['workHistoryUrl', 'writeWorkUrl'], 'writeWorkUrl(__id, __opts)', { ...g, __id: id, __opts: opts });
  let g = urlGlobals('http://lan/agent?foo=1#manage');
  assert.equal(write(g, 'w1', { push: false }), true);
  assert.deepEqual(plain(g.calls), [{ kind: 'replace', state: { __boardWork: 'w1' }, target: '/agent?foo=1&workId=w1#manage' }]);
  assert.equal(write(g, 'w1', { push: false }), false);
  assert.equal(g.calls.length, 1);
  assert.equal(write(g, 'w2', { push: true }), true);
  assert.deepEqual(plain(g.calls[1]), { kind: 'push', state: { __boardWork: 'w2' }, target: '/agent?foo=1&workId=w2#manage' });
  assert.equal(write(g, 'w2', { push: true }), false);
  assert.equal(g.calls.length, 2);
  assert.equal(write(g, null, { push: false }), true);
  assert.equal(g.calls[2].target, '/agent?foo=1#manage');
  assert.equal(g.calls[2].state.__boardWork, null);
  assert.doesNotMatch(JSON.stringify(g.calls), /token|invite|Bearer|secret/i);

  g = urlGlobals('http://lan/agent?workId=w1', { __boardWork: 'w1', __boardLayer: 'board-layer-1' });
  assert.equal(write(g, 'w2', { push: true }), true);
  assert.deepEqual(plain(g.calls), [{ kind: 'replace', state: { __boardWork: 'w2' }, target: '/agent?workId=w2' }]);
  assert.equal(g.history.state.__boardLayer, undefined);
});

test('presence summary separates last online heartbeat time from last task poll and shows unknown', () => {
  const time = (value) => 'T(' + value + ')';
  const online = runPrompt('presenceSummary', [{ online: true, lastSeenAt: 'seen', lastPollAt: 'polled' }], { time });
  assert.match(online, /在线/);
  assert.match(online, /最近在线 T\(seen\)/);
  assert.match(online, /最近查单 T\(polled\)/);
  const unknown = runPrompt('presenceSummary', [{ online: false, lastSeenAt: 'seen', lastPollAt: null }], { time });
  assert.match(unknown, /离线/);
  assert.match(unknown, /最近在线 T\(seen\)/);
  assert.match(unknown, /最近查单 未知/);
  const empty = runPrompt('presenceSummary', [null], { time });
  assert.match(empty, /最近在线 未知/);
  assert.match(empty, /最近查单 未知/);
});

test('board responsibility summary names current responsible seats and next steps', () => {
  const tasks = [
    { status: 'decision', responsibleSeats: ['decision'], responsibleName: '决策 · A', nextStep: '等待决策席裁决' },
    { status: 'review', responsibleSeats: ['reviewer-1'], responsibleName: '评审 1 · B', nextStep: '等待指定评审完成评审' },
    { status: 'done', responsibleSeats: [], responsibleName: null, nextStep: '任务已完成' },
    { status: 'decision', responsibleSeats: ['decision'], responsibleName: '决策 · A', nextStep: '等待决策席裁决' },
  ];
  const summary = runPrompt('boardResponsibilitySummary', [tasks], {});
  assert.match(summary, /^当前责任席：/);
  assert.match(summary, /决策 · A（等待决策席裁决） 2 项/);
  assert.match(summary, /评审 1 · B（等待指定评审完成评审） 1 项/);
  assert.equal(runPrompt('boardResponsibilitySummary', [[]], {}), '');
  assert.equal(runPrompt('boardResponsibilitySummary', [null], {}), '');
});

const dependencyModeNames = {
  report: '报告提交即可开始（report）',
  accepted: '验收通过才能开始（accepted）',
};
const dependencyStatusNames = {
  pending: '待处理', in_progress: '进行中', blocked: '已阻塞', review: '待评审',
  decision: '待决策', paused: '已暂停', done: '已完成', failed: '未通过', closed: '已关闭',
};
const dependencyGlobals = () => ({ dependencyModeNames, dependencyStatusNames });

test('ordinary collab create and edit forms expose dependency editing while relay create stays isolated', () => {
  const create = html.split('id="task-modal"')[1].split('</dialog>')[0];
  const edit = html.split('id="edit-task-modal"')[1].split('</dialog>')[0];
  for (const part of [create, edit]) {
    assert.match(part, /data-dependency-editor/);
    assert.match(part, /class="secondary small dependency-add"/);
    assert.match(part, /class="link dependency-clear"/);
  }
  assert.match(create, /id="create-dependencies"/);
  assert.match(edit, /id="edit-dependencies"/);
  const relay = html.split('id="long-task-modal"')[1].split('</dialog>')[0];
  assert.doesNotMatch(relay, /dependsOn|dependency-fieldset|dependency-add|dependency-clear/);
});

test('dependency details show current round, required round, satisfaction and blocked reason', () => {
  const g = dependencyGlobals();
  const functions = ['dependencyModeText', 'normalizeDependencyRound', 'dependencyBlockedReason', 'dependencyDetailText'];
  const render = (dep) => runWith(functions, 'dependencyDetailText(__dep)', { ...g, __dep: dep });
  const report = render({ taskId: 'u', title: '上游', condition: 'report', round: 2, satisfied: false, status: 'in_progress', currentRound: 1 });
  assert.match(report, /报告提交即可开始（report）/);
  assert.match(report, /当前轮 1/);
  assert.match(report, /要求轮次 第 2 轮/);
  assert.match(report, /未满足/);
  assert.match(report, /阻塞原因：上游第 2 轮尚未提交报告/);
  const anyReport = render({ taskId: 'u', title: '上游', condition: 'report', round: null, satisfied: false, status: 'pending', currentRound: 1 });
  assert.match(anyReport, /要求轮次 不指定/);
  assert.match(anyReport, /上游尚未提交报告/);
  const accepted = render({ taskId: 'u', title: '上游', condition: 'accepted', round: 2, satisfied: false, status: 'review', currentRound: 2 });
  assert.match(accepted, /验收通过才能开始（accepted）/);
  assert.match(accepted, /上游第 2 轮尚未验收通过/);
  assert.match(accepted, /status=done/);
  const ok = render({ taskId: 'u', title: '上游', condition: 'accepted', round: 2, satisfied: true, status: 'done', currentRound: 2 });
  assert.match(ok, /已满足/);
  assert.doesNotMatch(ok, /阻塞原因/);
  const invalid = render({ taskId: 'u', title: '上游', condition: 'report', round: '0', satisfied: false, status: 'pending', currentRound: 1 });
  assert.match(invalid, /要求轮次 无效/);
  assert.match(invalid, /阻塞原因：轮次须为正整数或留空/);
});

test('dependency rounds accept only empty or positive integers and satisfaction follows round mode', () => {
  const round = (value) => runWith(['normalizeDependencyRound'], 'normalizeDependencyRound(__v)', { __v: value });
  assert.equal(round(''), null);
  assert.equal(round(null), null);
  assert.equal(round(' 2 '), 2);
  assert.equal(round(3), 3);
  for (const bad of ['0', '-1', '1.5', '01', 'abc', '1e2', 0, -2, 1.2]) assert.equal(round(bad), undefined, String(bad));
  const sat = (condition, need, upstream) => runWith(['dependencySatisfied'], 'dependencySatisfied(__c, __r, __u)', { __c: condition, __r: need, __u: upstream });
  const reported = { status: 'decision', round: 2, events: [{ type: 'progress', round: 1 }, { type: 'report', round: 1 }, { type: 'decision', verdict: 'revise', round: 1 }] };
  assert.equal(sat('report', 1, reported), true);
  assert.equal(sat('report', 2, reported), false);
  assert.equal(sat('report', null, reported), true);
  const acceptedRound1 = { status: 'done', round: 1, events: [{ type: 'report', round: 1 }, { type: 'decision', verdict: 'accept', round: 1 }] };
  assert.equal(sat('accepted', 1, acceptedRound1), true);
  assert.equal(sat('accepted', 2, acceptedRound1), false);
  assert.equal(sat('accepted', null, acceptedRound1), true);
  assert.equal(sat('accepted', 1, { ...acceptedRound1, status: 'decision' }), false);
  const acceptedRound2 = { status: 'done', round: 2, events: [{ type: 'decision', verdict: 'accept', round: 2 }] };
  assert.equal(sat('accepted', 2, acceptedRound2), true);
  assert.equal(sat('accepted', 1, acceptedRound2), false);
  assert.equal(sat('report', 2, { status: 'in_progress', round: 2, events: [{ type: 'report', round: 1 }, { type: 'decision', verdict: 'revise', round: 1 }] }), false);
});

test('dependency payload validates rows, clears explicitly and respects read-only or unsupported states', () => {
  const formFor = (rows, extra = {}) => ({ __dependencyEditor: { editable: true, unsupported: false, hidden: false, rows, ...extra } });
  const payload = (form) => runWith(['normalizeDependencyRound', 'dependencyPayload'], 'dependencyPayload(__form)', { __form: form });
  assert.deepEqual(plain(payload(formFor([
    { taskId: 'a', condition: 'report', round: '' },
    { taskId: 'b', condition: 'accepted', round: '2' },
  ]))), [{ taskId: 'a', condition: 'report' }, { taskId: 'b', condition: 'accepted', round: 2 }]);
  assert.deepEqual(plain(payload(formFor([]))), []);
  assert.throws(() => payload(formFor([{ taskId: '', condition: 'report', round: '' }])), /请选择前置任务/);
  assert.throws(() => payload(formFor([{ taskId: 'a', condition: 'report', round: '0' }])), /正整数/);
  assert.throws(() => payload(formFor([
    { taskId: 'a', condition: 'report', round: '' },
    { taskId: 'a', condition: 'accepted', round: '' },
  ])), /不能重复/);
  assert.equal(payload(formFor([{ taskId: 'a', condition: 'report', round: '' }], { editable: false })), undefined);
  assert.equal(payload(formFor([{ taskId: 'a', condition: 'report', round: '' }], { unsupported: true })), undefined);
  assert.equal(payload(formFor([{ taskId: 'a', condition: 'report', round: '' }], { hidden: true })), undefined);
});

test('version and permission notices are explicit and save errors keep entered dependencies', () => {
  const unsupported = runPrompt('dependencyDefaultNotice', [{ hidden: false, unsupported: true, editable: false }], {});
  assert.match(unsupported.text, /版本不支持/);
  assert.match(unsupported.text, /只读/);
  assert.match(unsupported.text, /不会提交或丢弃/);
  const readonly = runPrompt('dependencyDefaultNotice', [{ hidden: false, unsupported: false, editable: false }], {});
  assert.match(readonly.text, /只读/);
  assert.match(readonly.text, /不可修改任务/);
  const notice = { textContent: '', hidden: true, className: 'dependency-notice' };
  const editor = { hidden: false, box: { querySelector: () => notice } };
  const form = { __dependencyEditor: editor };
  runWith(['setDependencyNotice', 'markDependencySaveError'], 'markDependencySaveError(__form, __error)', {
    __form: form,
    __error: { status: 403, message: '仅管理员或决策席可以修改任务信息。' },
  });
  assert.match(notice.textContent, /权限不足/);
  assert.match(notice.textContent, /已保留表单中的前置条件/);
  runWith(['setDependencyNotice', 'markDependencySaveError'], 'markDependencySaveError(__form, __error)', {
    __form: form,
    __error: { status: 400, message: 'unknown field dependsOn' },
  });
  assert.match(notice.textContent, /版本可能不支持 dependsOn/);
  assert.match(notice.textContent, /未静默丢弃/);
  assert.match(source, /if \(editor && editor\.dirty && dependencies !== undefined\) patch\.dependsOn = dependencies;/);
  assert.match(source, /const form = \$\("#create-task"\);\n  const editor = form\.__dependencyEditor;/);
  assert.match(source, /if \(dependencies && dependencies\.length\) body\.dependsOn = dependencies;/);
  assert.match(functionSource('openTaskEditor'), /!Array\.isArray\(task\.dependsOn\)/);
  assert.match(functionSource('openTaskEditor'), /editable/);
  assert.match(functionSource('renderDetail'), /dependencyDetailText\(dep\)/);
});

test('supervision admin panel exposes six categories, filters, threshold notice and deep links', () => {
  assert.match(html, /id="open-supervision"/);
  assert.match(html, /id="supervision-modal"/);
  for (const id of ['sup-work', 'sup-seat', 'sup-status', 'sup-reset', 'sup-columns', 'sup-separated', 'sup-leftover']) {
    assert.match(html, new RegExp(`id="${id}"`));
  }
  assert.match(html, /跨 Work 督办/);
  const labels = runPrompt('supervisionFilterStatusText', ['category:stalled'], { supervisionLabels: { stalled: '久无实质进度' }, statusNames: {} });
  assert.equal(labels, '久无实质进度');
  assert.match(source, /if \(!isAdmin\(\)\) \{[\s\S]*?仅管理员可以查看跨 Work 督办汇总/);
});

test('supervision timing text marks unknown time and separates stalled threshold from waiting time', () => {
  const render = (entry, thresholds) => runWith(
    ['supervisionDuration', 'supervisionTimingText'],
    'supervisionTimingText(__entry, __thresholds)',
    { time: (v) => v, __entry: entry, __thresholds: thresholds },
  );
  const thresholds = { stalledAfterMs: 1800000 };
  assert.match(render({ category: 'pending_start', waitingSinceAt: '2026-01-01T00:00:00.000Z', waitingAgeMs: 120000 }, thresholds), /尚未开工.*2 分钟/);
  assert.match(render({ category: 'pending_start', waitingSinceAt: null, waitingAgeMs: null }, thresholds), /等待时长未知/);
  assert.match(render({ category: 'stalled', lastSubstantiveAt: '2026-01-01T00:00:00.000Z', elapsedMs: 3660000 }, thresholds), /已停滞 61 分钟.*阈值 30 分钟/);
  assert.match(render({ category: 'stalled', lastSubstantiveAt: null, elapsedMs: null }, thresholds), /最近真实进度\/交付：未知.*已停滞 未知/);
  assert.match(render({ category: 'waiting_review', lastDeliveryAt: null, waitingSinceAt: null, waitingAgeMs: null }, thresholds), /报告交付：未知.*已等待 未知/);
  assert.match(render({ category: 'waiting_material', waitingSinceAt: null, waitingAgeMs: null }, thresholds), /请求时间未知/);
  assert.match(render({ category: 'healthy', started: true, timingKnown: false }, thresholds), /时间未知/);
  assert.match(render({ category: 'healthy', started: true, lastSubstantiveAt: '2026-01-01T00:00:00.000Z', elapsedMs: 120000 }, thresholds), /已过 2 分钟/);
});

test('supervision filters compare work, responsible seat, category, status and leftover separately', () => {
  const match = (entry, filters) => runWith(
    ['supervisionEntryMatches'],
    'supervisionEntryMatches(__entry, __filters)',
    { __entry: entry, __filters: filters },
  );
  const entry = { workId: 'w1', category: 'waiting_material', status: 'pending', responsibleSeats: ['source-1'], leftoverRequests: 0 };
  assert.equal(match(entry, {}), true);
  assert.equal(match(entry, { workId: 'w1' }), true);
  assert.equal(match(entry, { workId: 'w2' }), false);
  assert.equal(match(entry, { seat: 'w1::source-1' }), true);
  assert.equal(match(entry, { seat: 'w2::source-1' }), false);
  assert.equal(match(entry, { seat: 'source-1' }), true);
  assert.equal(match(entry, { seat: 'worker-1' }), false);
  assert.equal(match(entry, { status: 'category:waiting_material' }), true);
  assert.equal(match(entry, { status: 'category:stalled' }), false);
  assert.equal(match(entry, { status: 'status:pending' }), true);
  assert.equal(match(entry, { status: 'leftover' }), false);
  const ended = { workId: 'w1', category: 'ended', status: 'done', responsibleSeats: [], leftoverRequests: 1 };
  assert.equal(match(ended, { status: 'category:ended' }), true);
  assert.equal(match(ended, { status: 'leftover' }), true);
});

test('supervision deep links carry workId/taskId and filter scene; normal work switching clears jump params', () => {
  let g = urlGlobals('http://lan:8766/agent?foo=1&workId=w1#manage');
  const href = runWith(['supervisionTaskHref'], 'supervisionTaskHref(__entry, __filters)', {
    ...g,
    __entry: { workId: 'w2', taskId: 'task-9' },
    __filters: { workId: 'w2', seat: 'w2::worker-1', status: 'category:stalled' },
  });
  assert.equal(href, '/agent?foo=1&workId=w2&taskId=task-9&supFrom=1&supWork=w2&supSeat=w2%3A%3Aworker-1&supStatus=category%3Astalled#manage');
  g = urlGlobals('http://lan:8766/agent?foo=1&workId=w2&taskId=task-9&supFrom=1&supWork=w2&supSeat=w2%3A%3Aworker-1&supStatus=category%3Astalled#manage');
  const ret = plain(runWith(['readSupervisionReturn'], 'readSupervisionReturn()', g));
  assert.deepEqual(ret, { workId: 'w2', seat: 'w2::worker-1', status: 'category:stalled' });
  assert.equal(runWith(['readTaskUrl'], 'readTaskUrl()', g), 'task-9');
  const cleared = runWith(['workHistoryUrl'], 'workHistoryUrl("w3", { clearJump: true })', g);
  assert.equal(cleared, '/agent?foo=1&workId=w3#manage');
  const untouched = runWith(['workHistoryUrl'], 'workHistoryUrl("w3")', g);
  assert.match(untouched, /taskId=task-9/);
  assert.match(source, /const urlTaskId = readTaskUrl\(\);/);
  assert.match(functionSource('jumpToSupervisionTask'), /searchParams\.set\("workId", entry\.workId\)/);
  assert.match(functionSource('jumpToSupervisionTask'), /searchParams\.set\("taskId", entry\.taskId\)/);
  assert.match(functionSource('jumpToSupervisionTask'), /sync\(\{ workId: entry\.workId, taskId: entry\.taskId \}\)/);
  assert.match(functionSource('jumpToSupervisionTask'), /#filter"\)\.value = "all"/);
  assert.match(functionSource('renderWorks'), /renderSupervisionReturn\(\)/);
});

test('supervision clears rendered DOM/cache on exit, role switch and failure and rejects stale responses', () => {
  assert.match(functionSource('leave'), /resetSupervisionState\(\)/);
  assert.match(functionSource('enter'), /resetSupervisionState\(\)/);
  assert.match(functionSource('renderWorks'), /ensureSupervisionSession\(\)/);
  const reset = functionSource('resetSupervisionState');
  assert.match(reset, /supervisionEpoch\+\+/);
  assert.match(reset, /supervisionRequestSeq\+\+/);
  assert.match(reset, /supervisionState\.data = null/);
  assert.match(reset, /supervisionState\.session = ""/);
  assert.match(reset, /clearSupervisionDom\(\)/);
  assert.match(reset, /closeDialogForNavigation\(modal\)/);
  const clear = functionSource('clearSupervisionDom');
  for (const term of ['supervision-thresholds', 'sup-error', 'sup-matched', 'sup-loading', 'sup-work', 'sup-seat', 'sup-status', 'sup-columns', 'sup-separated', 'sup-leftover', 'sup-leftover-wrap', 'sup-empty']) {
    assert.ok(clear.includes(term), term);
  }
  const render = functionSource('renderSupervision');
  assert.match(render, /ensureSupervisionSession\(\)/);
  assert.match(render, /if \(!data\) \{\n    \$\("#supervision-thresholds"\)\.textContent = "";/);
  assert.match(render, /for \(const id of \["sup-work", "sup-seat", "sup-status", "sup-columns", "sup-separated", "sup-leftover"\]\)/);
  assert.match(render, /sup-leftover-wrap"\)\.hidden = true/);
  const load = functionSource('loadSupervision');
  assert.match(load, /const epoch = supervisionEpoch;/);
  assert.match(load, /const requestId = \+\+supervisionRequestSeq;/);
  assert.match(load, /const session = supervisionSessionKey\(\);/);
  assert.match(load, /if \(supervisionResponseStale\(epoch, requestId, session\)\)/);
  assert.match(load, /supervisionState\.session = session/);
  assert.match(load, /supervisionState\.session = ""/);
  assert.match(load, /supervisionState\.filters = \{ workId: "", seat: "", status: "" \}/);
  const ensure = functionSource('ensureSupervisionSession');
  assert.match(ensure, /supervisionState\.session && supervisionState\.session !== session/);
  assert.match(ensure, /!isAdmin\(\)/);
  assert.equal(runWith(['supervisionSessionKey'], 'supervisionSessionKey()', {
    state: { token: 't', identity: { role: 'admin', id: 'admin' } },
  }), 't|admin|admin');
  const stale = (args, globals) => runWith(['supervisionResponseStale'], 'supervisionResponseStale(...__args)', {
    supervisionEpoch: 2, supervisionRequestSeq: 5, supervisionSessionKey: () => 's2', isAdmin: () => true,
    __args: args, ...globals,
  });
  assert.equal(stale([2, 5, 's2']), false);
  assert.equal(stale([1, 5, 's2']), true);
  assert.equal(stale([2, 4, 's2']), true);
  assert.equal(stale([2, 5, 'old']), true);
  assert.equal(stale([2, 5, 's2'], { isAdmin: () => false }), true);
});

test('ordinary collab forms expose optional checklist editor while relay creation stays isolated', () => {
  const create = html.split('id="task-modal"')[1].split('</dialog>')[0];
  const edit = html.split('id="edit-task-modal"')[1].split('</dialog>')[0];
  for (const part of [create, edit]) {
    assert.match(part, /data-checklist-editor/);
    assert.match(part, /class="secondary small checklist-add"/);
    assert.match(part, /class="dependency-notice checklist-notice"/);
  }
  assert.match(create, /id="create-checklist"/);
  assert.match(edit, /id="edit-checklist"/);
  const relay = html.split('id="long-task-modal"')[1].split('</dialog>')[0];
  assert.doesNotMatch(relay, /checklist-editor|checklist-add|data-checklist-editor/);
  assert.match(functionSource('renderDetail'), /collabChecklistSection\(task\)/);
  assert.match(functionSource('composer'), /composerChecklistInputs\(task\)/);
  assert.match(functionSource('composer'), /collectComposerChecklist\(form, task, append\.type\)/);
  assert.match(source, /if \(checklist\) body\.checklist = checklist;/);
  assert.match(source, /if \(checklist\) patch\.checklist = checklist;/);
});

test('checklist payload serializes stable ids/states and rejects empty, duplicate or invalid rows', () => {
  const globals = {
    checklistStatusNames: {
      pending: '待回应', responded: '已回应', needs_evidence: '证据不足',
      passed: '已通过', revise: '需重做', failed: '未通过', cancelled: '已取消',
    },
  };
  const payload = (rows) => runWith(['checklistItemsPayload'], 'checklistItemsPayload(__rows)', { ...globals, __rows: rows });
  assert.equal(payload([]), undefined);
  assert.deepEqual(plain(payload([
    { id: 'I1', title: '标题一', criterion: '标准一', active: true, existing: false },
    { id: '', title: '标题二', criterion: '标准二', active: true, existing: false },
  ])), { items: [
    { id: 'I1', title: '标题一', criterion: '标准一', state: 'active' },
    { title: '标题二', criterion: '标准二', state: 'active' },
  ] });
  assert.deepEqual(plain(payload([
    { id: 'I1', title: '标题一', criterion: '标准一', active: false, existing: true },
  ])), { items: [{ id: 'I1', title: '标题一', criterion: '标准一', state: 'cancelled', reason: '界面取消条目' }] });
  assert.throws(() => payload([{ id: '', title: '', criterion: '', active: true, existing: false }]), /不能为空/);
  assert.throws(() => payload([{ id: 'A', title: '', criterion: '标准', active: true, existing: false }]), /条目名称/);
  assert.throws(() => payload([{ id: 'A', title: '名称', criterion: ' ', active: true, existing: false }]), /验收标准/);
  assert.throws(() => payload([{ id: '', title: '名称', criterion: '标准', active: false, existing: false }]), /不能直接标记为取消/);
  assert.throws(() => payload([{ id: 'A', title: '', criterion: '标准', active: true, existing: true }]), /条目名称/);
  const label = runWith(['checklistStatusLabel'], 'checklistStatusLabel(__s)', { ...globals, __s: 'needs_evidence' });
  assert.equal(label, '证据不足');
});

test('checklist composer collects per-item responses/evidence and decision verdicts without leaking into FormData', () => {
  const collect = functionSource('collectComposerChecklist');
  assert.match(collect, /compose-item-file:checked/);
  assert.match(collect, /compose-item-event:checked/);
  assert.match(collect, /type: "report"/);
  assert.match(collect, /compose-item-verdict/);
  assert.match(collect, /请为每个未沿用条目选择逐项结论/);
  assert.match(collect, /compose-item-comment/);
  const inputs = functionSource('composerChecklistInputs');
  assert.match(inputs, /逐项.*回应与证据/);
  assert.match(inputs, /最终结论仅由决策席作出/);
  assert.doesNotMatch(inputs, /name\s*=\s*["'](type|text|target|replyTo|verdict)["']/);
});

test('round comparison labels item states, evidence changes and recorded source names', () => {
  const statusLabels = { responded: '已回应', unresponded: '未回应', carried_passed: '沿用通过', needs_verification: '待核实', cancelled: '已取消' };
  const changeLabels = { new: '新增', same_content: '相同内容', same_name_changed: '同名内容变化', missing: '证据缺失' };
  const relationLabels = { different_name_same_content: '不同名文件内容相同' };
  const labels = ['responded', 'unresponded', 'carried_passed', 'needs_verification', 'cancelled']
    .map((status) => runPrompt('roundCompareStatusLabel', [status], { roundCompareStatusLabels: statusLabels }));
  assert.deepEqual(labels, ['已回应', '未回应', '沿用通过', '待核实', '已取消']);
  const changes = ['new', 'same_content', 'same_name_changed', 'missing']
    .map((change) => runPrompt('roundCompareChangeLabel', [change], { roundCompareChangeLabels: changeLabels }));
  assert.deepEqual(changes, ['新增', '相同内容', '同名内容变化', '证据缺失']);
  const relation = runPrompt('roundCompareRelationLabel', ['different_name_same_content'], { roundCompareRelationLabels: relationLabels });
  assert.equal(relation, '不同名文件内容相同');
  const rename = runPrompt('roundCompareFileSourceText', [{
    serverName: 'report (3).txt', name: 'report (3).txt', sourceName: 'report.txt',
    serverRenamed: true, nameBasis: 'source_name',
  }], {});
  assert.match(rename, /原始名 report\.txt → 存储名 report \(3\)\.txt（服务端冲突改名；关联依据：上传原始名 source_name）/);
  const legacyName = runPrompt('roundCompareFileSourceText', [{
    serverName: 'report (3).txt', name: 'report (3).txt', sourceName: null,
    serverRenamed: false, nameBasis: 'server_name',
  }], {});
  assert.match(legacyName, /无原始名记录/);
  assert.doesNotMatch(legacyName, /去.*尾号|剥离/);
});

test('round comparison classifies current evidence by source name and sha only', () => {
  const item = {
    attachments: {
      current: [
        { name: 'report (3).txt', sha256: 'b'.repeat(64), eventId: 'r3', change: 'same_name_changed', relation: 'same_source_content_changed' },
        { name: 'copy.txt', sha256: 'a'.repeat(64), eventId: 'r3', change: 'same_content', relation: 'different_name_same_content' },
      ],
    },
  };
  const changed = runPrompt('roundCompareAttachmentChange', [
    item, { name: 'report (3).txt', sha256: 'b'.repeat(64), eventId: 'r3' }, 'current',
  ], {});
  assert.equal(changed.change, 'same_name_changed');
  const same = runPrompt('roundCompareAttachmentChange', [
    item, { name: 'copy.txt', sha256: 'a'.repeat(64), eventId: 'r3' }, 'current',
  ], {});
  assert.equal(same.relation, 'different_name_same_content');
  const previous = runPrompt('roundCompareAttachmentChange', [
    item, { name: 'copy.txt', sha256: 'a'.repeat(64), eventId: 'r3' }, 'previous',
  ], {});
  assert.equal(previous, null);
});

test('task detail includes read-only round comparison with side-by-side and narrow stacking styles', () => {
  assert.match(source, /api\("tasks\/compare"/);
  assert.match(source, /function roundCompareSection\(task\)/);
  assert.match(source, /content\.push\(roundCompareSection\(task\)\)/);
  assert.match(source, /roundCompareControls\(section, task, comparison\)/);
  assert.match(source, /entry\.dataset\.eventId = event\.id/);
  const css = fs.readFileSync(path.join(root, 'public/agent.css'), 'utf8');
  // Each grid stacks by default. Only the wide layout requests two columns.
  const wide = css.match(/@media\s*\(min-width:\s*1100px\)\s*\{(?:[^{}]|\{[^{}]*\})*\}/g) || [];
  for (const selector of ['.round-compare-grid', '.round-compare-raw-grid']) {
    const rules = css.split(selector + ' {').slice(1).map(part => part.split('}')[0]);
    assert.equal(rules.length, 2, selector);
    assert.match(rules[0], /display:\s*grid/);
    assert.doesNotMatch(rules[0], /grid-template-columns|grid-auto-flow:\s*column/);
    assert.ok(wide.some(block => block.includes(selector + ' {' + rules[1] + '}')), selector);
    assert.match(rules[1], /grid-template-columns:\s*repeat\(2,\s*minmax\(0,\s*1fr\)\)/);
  }
});
