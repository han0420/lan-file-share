"use strict";

const $ = (selector) => document.querySelector(selector);
const statusNames = {
  pending: "待处理", in_progress: "进行中", blocked: "已阻塞", review: "待评审",
  decision: "待决策", paused: "已暂停", done: "已完成", failed: "未通过", closed: "已关闭",
};
const longStatusNames = {
  pending: "待接手", in_progress: "进行中", blocked: "已阻塞", review: "进行中",
  decision: "进行中", paused: "已暂停", done: "已完成", failed: "未通过", closed: "已关闭",
};
const todoNames = { execute: "待执行", review: "待我评审", decide: "待我裁决", material: "待补资料" };
const waitingNames = {
  dependency: "等待前置", blocked: "已阻塞", review: "待评审", decision: "待裁决",
  paused: "已暂停", closed: "已关闭", archived: "已归档",
};
function collabTodos(task) {
  if (Array.isArray(task?.todos)) return task.todos;
  return task?.todo ? [task.todo] : [];
}
function todoLabel(task, todo) {
  if (todo === "execute") {
    if (task?.state === "assigned") return "待开工";
    if (task?.state === "in_progress") return "待续做";
  }
  return todoNames[todo] || todo;
}
function collabStateName(task) {
  const labels = {
    assigned: "已分派待开工", in_progress: "本轮已开工，可续做", pending_reply: "待回复",
    review: "待我评审", decide: "待我裁决", waiting_dependency: "等待前置",
    blocked: "已阻塞", waiting_review: "等待评审", waiting_decision: "等待裁决",
    paused: "已暂停", closed: "已关闭", archived: "已归档",
    done: "已完成", failed: "未通过", idle: "无本人待办",
  };
  return labels[task?.state] || statusNames[task?.status] || task?.state || "";
}
function collabWaitingText(waiting) {
  if (!waiting) return "";
  const reason = waitingNames[waiting.reason] || waiting.reason || "等待";
  return reason + (waiting.detail ? "：" + waiting.detail : "");
}
const dependencyModeNames = {
  report: "报告提交即可开始（report）",
  accepted: "验收通过才能开始（accepted）",
};
const dependencyStatusNames = {
  pending: "待处理", in_progress: "进行中", blocked: "已阻塞", review: "待评审",
  decision: "待决策", paused: "已暂停", done: "已完成", failed: "未通过", closed: "已关闭",
};
let dependencyRequestSeq = 0;
function dependencyModeText(condition) {
  return dependencyModeNames[condition] || ("未知条件（" + condition + "）");
}
function normalizeDependencyRound(value) {
  if (value === "" || value === null || value === undefined) return null;
  const text = String(value).trim();
  if (!/^[1-9]\d*$/.test(text)) return undefined;
  const round = Number(text);
  return Number.isSafeInteger(round) && round >= 1 ? round : undefined;
}
function dependencySatisfied(condition, round, upstream) {
  if (!upstream || !Array.isArray(upstream.events)) return false;
  const matches = (value) => round === null || round === undefined || value === round;
  if (condition === "accepted") {
    return upstream.status === "done" && upstream.events.some((event) =>
      event.type === "decision" && event.verdict === "accept" && matches(event.round));
  }
  if (condition === "report") {
    return upstream.events.some((event) => event.type === "report" && matches(event.round));
  }
  return false;
}
function dependencyBlockedReason(dep) {
  const current = Number.isInteger(dep.currentRound) ? "上游当前第 " + dep.currentRound + " 轮" : "上游当前轮次未知";
  const status = dep.status ? (dependencyStatusNames[dep.status] || dep.status) : "状态未知";
  const round = dep.round ? "第 " + dep.round + " 轮" : "";
  if (dep.condition === "accepted") {
    return (round ? "上游" + round + "尚未验收通过" : "上游尚未验收通过") +
      "（需 status=done 且有" + (round ? "该轮 " : " ") + "accept 裁决；" + current + "，" + status + "）";
  }
  return (round ? "上游" + round + "尚未提交报告" : "上游尚未提交报告") +
    "（" + current + "，" + status + "）";
}
function dependencyDetailText(dep) {
  if (!dep) return "";
  const title = dep.title || dep.taskId || "前置任务";
  const round = normalizeDependencyRound(dep.round);
  const required = round === null ? "不指定" : round === undefined ? "无效" : "第 " + round + " 轮";
  const current = Number.isInteger(dep.currentRound) ? String(dep.currentRound) : "未知";
  const base = title + "：" + dependencyModeText(dep.condition) + " · 当前轮 " + current + " · 要求轮次 " + required + " · ";
  if (round === undefined) return base + "未满足（阻塞原因：轮次须为正整数或留空）";
  if (dep.loading) return base + "核对中…";
  if (dep.error) return base + "无法确认（" + dep.error + "）";
  if (dep.satisfied === true) return base + "已满足";
  if (dep.satisfied === false) return base + "未满足（阻塞原因：" + dependencyBlockedReason(dep) + "）";
  return base + "待保存确认";
}
function dependencyKey(dep) {
  const round = normalizeDependencyRound(dep.round);
  const normalized = round === null ? "" : round === undefined ? "invalid" : String(round);
  return (dep.taskId || "") + "|" + (dep.condition === "accepted" ? "accepted" : "report") + "|" + normalized;
}
function dependencyPayload(form) {
  const editor = form && form.__dependencyEditor;
  if (!editor || !editor.editable || editor.unsupported || editor.hidden) return undefined;
  const payload = [];
  for (const dep of editor.rows) {
    if (!dep.taskId) throw new Error("请选择前置任务，或移除尚未选择任务的行。");
    const round = normalizeDependencyRound(dep.round);
    if (round === undefined) throw new Error("前置条件轮次须为正整数，或留空表示不指定。");
    if (payload.some((item) => item.taskId === dep.taskId)) throw new Error("同一个前置任务不能重复添加。");
    const item = { taskId: dep.taskId, condition: dep.condition === "accepted" ? "accepted" : "report" };
    if (round !== null) item.round = round;
    payload.push(item);
  }
  return payload;
}
function dependencyRowFromView(entry) {
  const condition = entry?.condition === "accepted" ? "accepted" : "report";
  const round = Number.isInteger(entry?.round) && entry.round >= 1 ? entry.round : null;
  const row = {
    taskId: typeof entry?.taskId === "string" ? entry.taskId : "",
    title: typeof entry?.title === "string" ? entry.title : "",
    condition,
    round,
    currentRound: Number.isInteger(entry?.currentRound) ? entry.currentRound : null,
    status: typeof entry?.status === "string" ? entry.status : "",
    satisfied: typeof entry?.satisfied === "boolean" ? entry.satisfied : undefined,
    loading: false,
    error: "",
    upstream: null,
    evaluatedKey: "",
    invalidRound: false,
    requestId: 0,
    _taskSelect: null,
    _conditionSelect: null,
    _roundInput: null,
    _statusNode: null,
    _removeButton: null,
  };
  row.evaluatedKey = dependencyKey(row);
  return row;
}
function dependencyTaskCandidates(editor) {
  return (state.tasks || []).filter((task) => task.id !== editor.taskId);
}
function dependencyTaskOption(editor, dep, task) {
  const usedByOther = editor.rows.some((other) => other !== dep && other.taskId === task.id);
  const round = Number.isInteger(task.round) ? "第 " + task.round + " 轮" : "轮次未知";
  const status = dependencyStatusNames[task.status] || task.status || "状态未知";
  const option = new Option(task.title + "（" + round + " · " + status + "）" + (usedByOther ? "（已选）" : ""), task.id, false, dep.taskId === task.id);
  option.disabled = usedByOther;
  return option;
}
function dependencyTaskOptions(editor, dep) {
  const placeholder = new Option("请选择同 Work 前置任务", "", false, !dep.taskId);
  placeholder.disabled = true;
  const options = [placeholder];
  const candidates = dependencyTaskCandidates(editor);
  for (const task of candidates) options.push(dependencyTaskOption(editor, dep, task));
  if (dep.taskId && !candidates.some((task) => task.id === dep.taskId)) {
    options.push(new Option(dep.title || dep.taskId, dep.taskId, false, true));
  }
  return options;
}
function updateDependencyTaskOptions(editor) {
  for (const dep of editor.rows) {
    if (!dep._taskSelect) continue;
    dep._taskSelect.replaceChildren(...dependencyTaskOptions(editor, dep));
    dep._taskSelect.value = dep.taskId || "";
  }
}
function dependencyDefaultNotice(editor) {
  if (editor.hidden) return { text: "", tone: "" };
  if (editor.unsupported) {
    return {
      text: "当前服务未返回 dependsOn 前置条件字段，可能版本不支持；前置条件区为只读，不会提交或丢弃条件，修改其他字段仍可保存。",
      tone: "warning",
    };
  }
  if (!editor.editable) {
    return { text: "只读：当前身份或归档状态不可修改任务，以下为现有前置条件，不提供编辑与提交。", tone: "warning" };
  }
  return { text: "", tone: "" };
}
function setDependencyNotice(editor, text, tone) {
  const notice = editor.box.querySelector(".dependency-notice");
  if (!notice) return;
  notice.textContent = text || "";
  notice.hidden = !text;
  notice.className = "dependency-notice" + (tone ? " " + tone : "");
}
function refreshDependencyNotice(editor) {
  const notice = dependencyDefaultNotice(editor);
  setDependencyNotice(editor, notice.text, notice.tone);
}
function markDependencySaveError(form, error) {
  const editor = form && form.__dependencyEditor;
  if (!editor || editor.hidden) return;
  const message = String(error?.message || error || "保存失败");
  const unsupported = error?.status === 404 || error?.status === 405 || /dependsOn|不支持|unknown field|extra field/i.test(message);
  const prefix = error?.status === 403 ? "权限不足：" : unsupported ? "当前服务版本可能不支持 dependsOn：" : "";
  setDependencyNotice(editor, prefix + message + "；已保留表单中的前置条件，未静默丢弃。", "warning");
}
function updateDependencyRowStatus(editor, dep) {
  const node = dep._statusNode;
  if (!node) return;
  node.textContent = dep.taskId ? dependencyDetailText(dep) : "请选择同 Work 的前置任务。";
  node.classList.toggle("is-satisfied", Boolean(dep.taskId) && dep.satisfied === true && !dep.loading && !dep.error && !dep.invalidRound);
  node.classList.toggle("is-blocked", Boolean(dep.taskId) && (dep.satisfied === false || Boolean(dep.error) || Boolean(dep.invalidRound)));
}
function renderDependencyEditor(editor) {
  const box = editor.box;
  box.hidden = editor.hidden;
  if (editor.hidden) return;
  const list = box.querySelector(".dependency-list");
  const add = box.querySelector(".dependency-add");
  const clear = box.querySelector(".dependency-clear");
  const empty = box.querySelector(".dependency-empty");
  const candidates = dependencyTaskCandidates(editor);
  const readonly = !editor.editable || editor.unsupported;
  const rows = [];
  editor.rows.forEach((dep, index) => {
    const row = el("div", "dependency-row");
    row.dataset.index = String(index);
    const fields = el("div", "dependency-fields");
    const taskLabel = el("label", "", "前置任务");
    const taskSelect = el("select");
    taskSelect.dataset.field = "task";
    taskSelect.append(...dependencyTaskOptions(editor, dep));
    taskSelect.value = dep.taskId || "";
    taskSelect.disabled = readonly;
    taskSelect.setAttribute("aria-label", "前置任务");
    taskLabel.append(taskSelect);
    const conditionLabel = el("label", "", "满足条件");
    const conditionSelect = el("select");
    conditionSelect.dataset.field = "condition";
    conditionSelect.append(
      new Option(dependencyModeNames.report, "report", false, dep.condition === "report"),
      new Option(dependencyModeNames.accepted, "accepted", false, dep.condition === "accepted"),
    );
    conditionSelect.value = dep.condition;
    conditionSelect.disabled = readonly;
    conditionSelect.setAttribute("aria-label", "满足条件");
    conditionLabel.append(conditionSelect);
    const roundLabel = el("label", "", "轮次（可选）");
    const roundInput = el("input");
    roundInput.type = "text";
    roundInput.inputMode = "numeric";
    roundInput.autocomplete = "off";
    roundInput.placeholder = "不指定";
    roundInput.dataset.field = "round";
    roundInput.value = dep.round === null || dep.round === undefined ? "" : String(dep.round);
    roundInput.disabled = readonly;
    roundInput.setAttribute("aria-label", "要求轮次（可选正整数）");
    roundLabel.append(roundInput);
    const removeButton = button("移除", "secondary small dependency-remove", () => removeDependencyRow(editor, dep));
    removeButton.disabled = readonly;
    removeButton.setAttribute("aria-label", "移除前置任务：" + (dep.title || dep.taskId || "未选择"));
    const status = el("p", "dependency-status");
    status.dataset.field = "status";
    status.id = "dependency-status-" + (editor.prefix || "d") + "-" + index;
    status.setAttribute("role", "status");
    status.setAttribute("aria-live", "polite");
    taskSelect.setAttribute("aria-describedby", status.id);
    conditionSelect.setAttribute("aria-describedby", status.id);
    roundInput.setAttribute("aria-describedby", status.id);
    dep._taskSelect = taskSelect;
    dep._conditionSelect = conditionSelect;
    dep._roundInput = roundInput;
    dep._statusNode = status;
    dep._removeButton = removeButton;
    taskSelect.onchange = () => selectDependencyTask(editor, dep, taskSelect.value);
    conditionSelect.onchange = () => {
      dep.condition = conditionSelect.value === "accepted" ? "accepted" : "report";
      editor.dirty = true;
      reevaluateDependency(editor, dep, true);
    };
    roundInput.oninput = () => {
      dep.round = roundInput.value;
      dep.invalidRound = normalizeDependencyRound(dep.round) === undefined;
      editor.dirty = true;
      reevaluateDependency(editor, dep, false);
    };
    roundInput.onchange = () => {
      dep.round = roundInput.value;
      dep.invalidRound = normalizeDependencyRound(dep.round) === undefined;
      editor.dirty = true;
      reevaluateDependency(editor, dep, true);
    };
    fields.append(taskLabel, conditionLabel, roundLabel, removeButton);
    row.append(fields, status);
    rows.push(row);
  });
  list.replaceChildren(...rows);
  add.disabled = readonly || editor.rows.length >= candidates.length;
  add.title = add.disabled && candidates.length <= editor.rows.length ? "已选择全部同 Work 任务或当前不可编辑" : "";
  clear.disabled = readonly || !editor.rows.length;
  empty.hidden = editor.rows.length > 0;
  empty.textContent = candidates.length ? "未设置前置条件" : "当前 Work 暂无其他任务可作前置条件";
  for (const dep of editor.rows) updateDependencyRowStatus(editor, dep);
}
function selectDependencyTask(editor, dep, taskId) {
  if (!editor.editable || editor.unsupported) return;
  refreshDependencyNotice(editor);
  dep.taskId = taskId || "";
  const task = (state.tasks || []).find((item) => item.id === dep.taskId);
  dep.title = task?.title || (dep.taskId ? dep.taskId : "");
  dep.currentRound = Number.isInteger(task?.round) ? task.round : null;
  dep.status = typeof task?.status === "string" ? task.status : "";
  dep.satisfied = undefined;
  dep.upstream = null;
  dep.evaluatedKey = "";
  dep.error = "";
  dep.invalidRound = normalizeDependencyRound(dep.round) === undefined;
  dep.loading = Boolean(dep.taskId);
  editor.dirty = true;
  updateDependencyTaskOptions(editor);
  updateDependencyRowStatus(editor, dep);
  if (dep.taskId) fetchDependencyUpstream(editor, dep);
}
function reevaluateDependency(editor, dep, shouldFetch) {
  refreshDependencyNotice(editor);
  const round = normalizeDependencyRound(dep.round);
  dep.invalidRound = round === undefined;
  if (dep.invalidRound) {
    dep.loading = false;
    dep.error = "";
    updateDependencyRowStatus(editor, dep);
    return;
  }
  const key = dependencyKey(dep);
  if (dep.evaluatedKey === key && dep.satisfied !== undefined) {
    dep.loading = false;
    dep.error = "";
    updateDependencyRowStatus(editor, dep);
    return;
  }
  dep.satisfied = undefined;
  dep.error = "";
  if (dep.upstream) {
    dep.currentRound = Number.isInteger(dep.upstream.round) ? dep.upstream.round : dep.currentRound;
    dep.status = typeof dep.upstream.status === "string" ? dep.upstream.status : dep.status;
    dep.satisfied = dependencySatisfied(dep.condition, round, dep.upstream);
    dep.evaluatedKey = key;
    dep.loading = false;
    updateDependencyRowStatus(editor, dep);
    return;
  }
  if (shouldFetch && dep.taskId) {
    dep.loading = true;
    updateDependencyRowStatus(editor, dep);
    fetchDependencyUpstream(editor, dep);
    return;
  }
  dep.loading = false;
  updateDependencyRowStatus(editor, dep);
}
async function fetchDependencyUpstream(editor, dep) {
  const workId = state.work?.id;
  const taskId = dep.taskId;
  if (!editor.editable || !workId || !taskId) return;
  const requestId = ++dependencyRequestSeq;
  dep.requestId = requestId;
  dep.loading = true;
  dep.error = "";
  updateDependencyRowStatus(editor, dep);
  try {
    const { task } = await api("tasks", { workId, id: taskId });
    if (dep.taskId !== taskId || dep.requestId !== requestId) return;
    dep.upstream = task;
    dep.title = task.title || dep.title;
    dep.currentRound = Number.isInteger(task.round) ? task.round : dep.currentRound;
    dep.status = typeof task.status === "string" ? task.status : dep.status;
    const round = normalizeDependencyRound(dep.round);
    if (round !== undefined) dep.satisfied = dependencySatisfied(dep.condition, round, task);
    dep.evaluatedKey = dependencyKey(dep);
    dep.loading = false;
    updateDependencyTaskOptions(editor);
  } catch (error) {
    if (dep.taskId !== taskId || dep.requestId !== requestId) return;
    dep.upstream = null;
    dep.loading = false;
    dep.error = error?.message || "读取上游任务失败";
    dep.satisfied = undefined;
  }
  updateDependencyRowStatus(editor, dep);
}
function addDependencyRow(editor) {
  if (!editor.editable || editor.unsupported || editor.hidden) return;
  const candidates = dependencyTaskCandidates(editor).filter((task) => !editor.rows.some((dep) => dep.taskId === task.id));
  if (!candidates.length) return;
  const task = candidates[0];
  const dep = dependencyRowFromView({
    taskId: task.id, title: task.title, condition: "report", round: null,
    currentRound: task.round, status: task.status,
  });
  dep.satisfied = undefined;
  dep.evaluatedKey = "";
  dep.loading = true;
  editor.rows.push(dep);
  editor.dirty = true;
  refreshDependencyNotice(editor);
  renderDependencyEditor(editor);
  focusDependencyControl(dep._taskSelect);
  fetchDependencyUpstream(editor, dep);
}
function removeDependencyRow(editor, dep) {
  if (!editor.editable || editor.unsupported) return;
  const index = editor.rows.indexOf(dep);
  if (index < 0) return;
  editor.rows.splice(index, 1);
  editor.dirty = true;
  refreshDependencyNotice(editor);
  renderDependencyEditor(editor);
  const add = editor.box.querySelector(".dependency-add");
  if (add && !add.disabled) focusDependencyControl(add);
  else focusDependencyControl(editor.box.querySelector(".dependency-clear"));
}
function clearDependencyRows(editor) {
  if (!editor.editable || editor.unsupported || !editor.rows.length) return;
  editor.rows = [];
  editor.dirty = true;
  refreshDependencyNotice(editor);
  renderDependencyEditor(editor);
  const add = editor.box.querySelector(".dependency-add");
  if (add && !add.disabled) focusDependencyControl(add);
  else focusDependencyControl(editor.box.querySelector(".dependency-clear"));
}
function focusDependencyControl(node) {
  if (node && !node.disabled && typeof node.focus === "function") node.focus();
}
function initDependencyEditor(form, options) {
  const box = form.querySelector("[data-dependency-editor]");
  if (!box) return null;
  options = options || {};
  const hidden = isLongTask();
  const unsupported = Boolean(options.unsupported);
  const editable = !hidden && Boolean(options.editable) && !unsupported;
  const editor = {
    form,
    box,
    prefix: form.id === "create-task" ? "create" : "edit",
    taskId: options.task?.id || null,
    hidden,
    editable,
    unsupported,
    rows: hidden || !Array.isArray(options.dependencies) ? [] : options.dependencies.map(dependencyRowFromView),
    dirty: false,
  };
  form.__dependencyEditor = editor;
  box.hidden = hidden;
  const add = box.querySelector(".dependency-add");
  const clear = box.querySelector(".dependency-clear");
  if (add) add.onclick = () => addDependencyRow(editor);
  if (clear) clear.onclick = () => clearDependencyRows(editor);
  refreshDependencyNotice(editor);
  renderDependencyEditor(editor);
  return editor;
}
const checklistStatusNames = {
  pending: "待回应", responded: "已回应", needs_evidence: "证据不足",
  passed: "已通过", revise: "需重做", failed: "未通过", cancelled: "已取消",
};
const checklistVerdictNames = { pass: "通过", revise: "需重做", fail: "未通过" };
function checklistStatusLabel(status) {
  return checklistStatusNames[status] || status || "待回应";
}
function checklistItemsPayload(rows) {
  const items = [];
  for (const row of rows || []) {
    const id = String(row.id || "").trim();
    const title = String(row.title || "").trim();
    const criterion = String(row.criterion || "").trim();
    if (!title && !criterion && !id && !row.existing) {
      throw new Error("验收清单条目不能为空；请填写名称和验收标准，或移除空行。");
    }
    if (!title) throw new Error("请填写验收清单条目名称。");
    if (!criterion) throw new Error("请填写验收条目「" + (title || id) + "」的具体验收标准。");
    if (row.active === false && !row.existing) throw new Error("新验收条目不能直接标记为取消。");
    const item = { title, criterion, state: row.active === false ? "cancelled" : "active" };
    if (id) item.id = id;
    if (row.active === false && row.existing) item.reason = "界面取消条目";
    items.push(item);
  }
  if (!items.length) return undefined;
  return { items };
}
function checklistEditorPayload(form) {
  const editor = form && form.__checklistEditor;
  if (!editor || editor.hidden || !editor.editable) return undefined;
  return checklistItemsPayload(editor.rows);
}
function checklistEditorNotice(editor, text, tone) {
  const notice = editor.box.querySelector(".checklist-notice");
  if (!notice) return;
  notice.textContent = text || "";
  notice.hidden = !text;
  notice.className = "dependency-notice checklist-notice" + (tone ? " " + tone : "");
}
function renderChecklistEditorRow(editor, row) {
  const node = el("div", "checklist-editor-row" + (row.active === false ? " is-cancelled" : ""));
  const fields = el("div", "checklist-editor-fields");
  const idLabel = el("label", "", "条目 ID");
  const idInput = el("input");
  idInput.type = "text";
  idInput.className = "checklist-id";
  idInput.value = row.id || "";
  idInput.placeholder = row.existing ? "" : "可留空自动生成";
  idInput.readOnly = Boolean(row.existing);
  idInput.disabled = !editor.editable;
  idInput.maxLength = 64;
  idInput.oninput = () => { row.id = idInput.value; editor.dirty = true; };
  idLabel.append(idInput);
  const titleLabel = el("label", "", "名称");
  const titleInput = el("input");
  titleInput.type = "text";
  titleInput.className = "checklist-title";
  titleInput.value = row.title || "";
  titleInput.placeholder = "条目标题";
  titleInput.disabled = !editor.editable;
  titleInput.maxLength = 200;
  titleInput.oninput = () => { row.title = titleInput.value; editor.dirty = true; };
  titleLabel.append(titleInput);
  const criterionLabel = el("label", "checklist-standard", "验收标准");
  const criterionInput = el("textarea");
  criterionInput.className = "checklist-criterion";
  criterionInput.rows = 2;
  criterionInput.value = row.criterion || "";
  criterionInput.placeholder = "具体、可核对的标准；修改标准会使已通过项需重新验证";
  criterionInput.disabled = !editor.editable;
  criterionInput.oninput = () => { row.criterion = criterionInput.value; editor.dirty = true; };
  criterionLabel.append(criterionInput);
  let stateButton;
  if (row.existing) {
    stateButton = button(row.active === false ? "恢复（须重验）" : "取消条目", (row.active === false ? "secondary" : "link danger") + " small checklist-state",
      () => {
        row.active = row.active === false;
        editor.dirty = true;
        renderChecklistEditor(editor);
      });
    stateButton.disabled = !editor.editable;
  } else {
    stateButton = button("移除", "link danger small checklist-state", () => {
      editor.rows = editor.rows.filter((item) => item !== row);
      editor.dirty = true;
      renderChecklistEditor(editor);
    });
  }
  fields.append(idLabel, titleLabel, criterionLabel, stateButton);
  node.append(fields);
  return node;
}
function renderChecklistEditor(editor) {
  editor.box.hidden = editor.hidden;
  if (editor.hidden) return;
  const list = editor.box.querySelector(".checklist-editor-list");
  list.replaceChildren(...editor.rows.map((row) => renderChecklistEditorRow(editor, row)));
  const add = editor.box.querySelector(".checklist-add");
  const clear = editor.box.querySelector(".checklist-clear");
  const empty = editor.box.querySelector(".checklist-empty");
  if (add) add.disabled = !editor.editable;
  if (clear) {
    clear.hidden = editor.existing;
    clear.disabled = !editor.editable || !editor.rows.length;
  }
  if (empty) {
    empty.hidden = editor.rows.length > 0;
    empty.textContent = editor.existing ? "验收清单为空" : "未启用验收清单";
  }
}
function initChecklistEditor(form, options) {
  const box = form.querySelector("[data-checklist-editor]");
  if (!box) return null;
  const hidden = isLongTask();
  const items = Array.isArray(options.items) ? options.items : [];
  const editable = !hidden && Boolean(options.editable);
  const editor = {
    form, box, hidden, editable,
    existing: Boolean(options.existing),
    dirty: false,
    rows: items.map((item) => ({
      id: item.id || "",
      title: item.title || "",
      criterion: item.criterion || item.acceptance || "",
      active: item.active !== false,
      existing: true,
    })),
  };
  form.__checklistEditor = editor;
  box.hidden = hidden;
  const add = box.querySelector(".checklist-add");
  const clear = box.querySelector(".checklist-clear");
  if (add) add.onclick = () => {
    if (!editor.editable) return;
    editor.rows.push({ id: "", title: "", criterion: "", active: true, existing: false });
    editor.dirty = true;
    checklistEditorNotice(editor, "", "");
    renderChecklistEditor(editor);
    const rows = box.querySelectorAll(".checklist-title");
    rows[rows.length - 1]?.focus();
  };
  if (clear) clear.onclick = () => {
    if (!editor.editable || editor.existing) return;
    editor.rows = [];
    editor.dirty = true;
    renderChecklistEditor(editor);
  };
  let notice = "";
  let tone = "";
  if (!hidden && !editable) {
    notice = "只读：当前状态不可修改验收清单，历史裁决与证据保持不变。";
    tone = "warning";
  } else if (options.terminal) {
    notice = "任务已结束：验收清单仅可查看，历史裁决与证据保持不变。";
    tone = "warning";
  } else if (!hidden && options.existing && !editable) {
    notice = "只读：当前状态不可修改验收清单。";
    tone = "warning";
  } else if (hidden) {
    notice = "";
  }
  checklistEditorNotice(editor, notice, tone);
  renderChecklistEditor(editor);
  return editor;
}
function checklistEvidenceNodes(task, evidence) {
  const wrap = group("checklist-item-evidence");
  for (const ev of evidence || []) {
    if (ev.type === "file") {
      const file = (task.files || []).find((item) => item.name === ev.name && item.sha256 === ev.sha256);
      const text = "文件 " + (ev.name || "") + " · " + shortDigest(ev.sha256 || "") +
        (ev.available === false || ev.missing ? "（缺失/已变更）" : "");
      if (file && ev.available !== false && !ev.missing) {
        wrap.append(button(text + " · 下载", "link", () => run(null, () => downloadWorkFile(file))));
      } else {
        wrap.append(el("span", "muted-small", text));
      }
    } else {
      wrap.append(el("span", "muted-small",
        (ev.type === "report" ? "报告证据" : "事件证据") + " · " +
        String(ev.eventId || "").slice(0, 8) + " · 第 " + (ev.eventRound ?? "?") + " 轮" +
        (ev.available === false ? "（缺失）" : "")));
    }
  }
  return wrap;
}
function checklistItemHistoryText(record) {
  const bits = ["第 " + record.round + " 轮", checklistStatusLabel(record.status)];
  if (record.required) bits.push("本轮必验");
  if (record.carried) bits.push("沿用第 " + (record.carriedFromRound ?? "?") + " 轮通过");
  if (record.decision) {
    bits.push("裁决：" + (checklistVerdictNames[record.decision.verdict] || record.decision.verdict) +
      (record.decision.reason ? "（" + record.decision.reason + "）" : ""));
  }
  if (record.response) bits.push("回应：" + record.response.text);
  if (record.response?.evidence?.length) bits.push("证据 " + record.response.evidence.length + " 项");
  return bits.join(" · ");
}
function collabChecklistSection(task) {
  const checklist = task.checklist;
  const section = group("collab-checklist");
  section.append(el("h3", "", "验收清单"));
  const summary = "已通过 " + checklist.completed + " / " + checklist.total + " 项，剩余 " + checklist.remaining + " 项";
  section.append(el("p", "collab-checklist-progress", summary +
    (checklist.responded ? " · 已回应 " + checklist.responded : "") +
    (checklist.needsEvidence ? " · 证据不足 " + checklist.needsEvidence : "") +
    (checklist.cancelledCount ? " · 已取消 " + checklist.cancelledCount : "") +
    " · 第 " + checklist.round + " 轮"));
  for (const item of checklist.items) {
    const node = group("checklist-item" + (item.active === false ? " is-cancelled" : ""));
    node.dataset.itemId = item.id;
    node.dataset.status = item.status;
    const head = group("checklist-item-head",
      chip(item.id, "files"),
      el("strong", "", item.title),
      chip(checklistStatusLabel(item.status), item.status === "passed" ? "done" : ["revise", "failed", "needs_evidence"].includes(item.status) ? "priority" : item.status === "cancelled" ? "" : "todo"));
    if (item.required) head.append(chip("本轮必验", "priority"));
    if (item.carried) head.append(chip("沿用第 " + (item.carriedFromRound ?? "?") + " 轮通过", "done"));
    if (item.standardVersion > 1) head.append(chip("标准 v" + item.standardVersion, ""));
    node.append(head);
    node.append(el("p", "checklist-item-criterion", "标准：" + item.criterion));
    if (!item.active) node.append(el("p", "checklist-item-line", "已取消" + (item.cancelReason ? "：" + item.cancelReason : "")));
    if (item.decision) {
      node.append(el("p", "checklist-item-line",
        "裁决：" + (checklistVerdictNames[item.decision.verdict] || item.decision.verdict) +
        " · 第 " + (item.decisionSourceRound ?? item.decision.round) + " 轮 · " +
        (item.decision.author || "") + (item.decision.reason ? " · " + item.decision.reason : "")));
    }
    if (item.response) {
      node.append(el("p", "checklist-item-line",
        "回应（第 " + item.response.round + " 轮 · " + (item.response.author || "") + "）：" + item.response.text));
      if (item.evidence?.length) node.append(checklistEvidenceNodes(task, item.evidence));
      else node.append(el("p", "checklist-item-line", "有效证据：无（证据不足，不能冒充通过）"));
    }
    if (item.reviewComments?.length) {
      const comments = group("checklist-item-children");
      for (const comment of item.reviewComments) {
        comments.append(el("div", "", "评审 " + (comment.author || "") + "（" + (comment.verdict ? (verdictNames[comment.verdict] || comment.verdict) : "意见") + "）：" + comment.comment));
      }
      node.append(comments);
    }
    const history = Array.isArray(item.history) ? item.history : [];
    if (history.length > 1 || (item.standardHistory || []).length) {
      const details = el("details");
      details.append(el("summary", "", "轮次历史与标准变更 · " + history.length + " 轮" +
        ((item.standardHistory || []).length ? " · 标准变更 " + item.standardHistory.length + " 次" : "")));
      const list = el("ul", "checklist-item-children");
      for (const record of history) {
        list.append(el("li", "", checklistItemHistoryText(record)));
      }
      for (const change of item.standardHistory || []) {
        list.append(el("li", "", "标准变更 v" + (change.standardVersion || "") + "（第 " + (change.round || "?") + " 轮）：" +
          (change.reason || "") + " · 旧标准：" + (change.criterion || "")));
      }
      details.append(list);
      node.append(details);
    }
    section.append(node);
  }
  return section;
}
const roundCompareStatusLabels = {
  responded: "已回应", unresponded: "未回应", carried_passed: "沿用通过",
  needs_verification: "待核实", cancelled: "已取消",
};
const roundCompareChangeLabels = {
  new: "新增", same_content: "相同内容", same_name_changed: "同名内容变化", missing: "证据缺失",
};
const roundCompareRelationLabels = {
  same_source_same_content: "同源文件内容未变化",
  same_source_content_changed: "同源文件内容已更新",
  different_name_same_content: "不同名文件内容相同",
  new_file: "新增附件",
  file_missing_or_version_changed: "文件缺失或版本变化",
};
let roundCompareSelections = {};
let roundCompareRequestSeq = 0;
function resetRoundCompareState() {
  roundCompareRequestSeq++;
  roundCompareSelections = {};
}
function roundCompareKey(task) {
  return (state.work?.id || task.workId || "") + ":" + task.id;
}
function roundCompareStatusLabel(status) {
  return roundCompareStatusLabels[status] || status || "待核实";
}
function roundCompareStatusChipType(status) {
  if (status === "carried_passed") return "done";
  if (status === "unresponded" || status === "needs_verification") return "priority";
  return status === "responded" ? "files" : "";
}
function roundCompareChangeLabel(change) {
  return roundCompareChangeLabels[change] || change || "";
}
function roundCompareRelationLabel(relation) {
  return roundCompareRelationLabels[relation] || relation || "";
}
function roundCompareVerdictLabel(verdict) {
  if (verdict === "pass") return "通过";
  if (verdict === "fail") return "未通过";
  return verdictNames[verdict] || verdict || "";
}
function roundCompareFileSourceText(entry) {
  const server = entry.serverName || entry.name || "";
  const source = entry.sourceName || "";
  if (entry.serverRenamed && source) {
    const basis = entry.nameBasis === "source_name" ? "；关联依据：上传原始名 source_name" : "";
    return "原始名 " + source + " → 存储名 " + server + "（服务端冲突改名" + basis + "）";
  }
  if (source && source !== server) return "原始名 " + source + " → 存储名 " + server;
  if (entry.nameBasis) {
    return "文件名 " + server + "（来源依据：" + (entry.nameBasis === "source_name" ? "上传原始名 source_name" : "存储名 server_name，无原始名记录") + "）";
  }
  return "文件名 " + server;
}
function roundCompareTime(value) {
  return value ? time(value) : "";
}
function roundCompareLiveSection(task) {
  return [...document.querySelectorAll("#round-compare")].find((node) => node.dataset.taskId === task.id) || null;
}
async function jumpToEvent(task, eventId) {
  if (!eventId) return;
  const find = () => [...document.querySelectorAll("#detail .event")].find((node) => node.dataset.eventId === eventId);
  let target = find();
  if (!target) {
    try {
      const { task: full } = await api("tasks", { workId: task.workId, id: task.id });
      if (state.detail?.id === task.id && state.detail?.workId === task.workId && Array.isArray(full.events)) {
        state.detail = {
          ...state.detail, events: full.events, eventStart: 0,
          eventCount: full.eventCount, hasMore: false,
        };
        renderDetail(state.detail);
        target = find();
      }
    } catch { /* fall through */ }
  }
  if (!target) {
    notify("未找到原记录，请查看完整时间线", true);
    return;
  }
  target.scrollIntoView({ block: "center", behavior: "smooth" });
  target.classList.add("event-focus");
  window.setTimeout(() => target.classList.remove("event-focus"), 2400);
  notify("已定位原记录");
}
function roundCompareEventButton(task, eventId) {
  if (!eventId) return el("span");
  const node = button("定位原记录", "link round-compare-event-link", () => { jumpToEvent(task, eventId); }, "doc");
  node.title = "原记录 " + eventId;
  node.dataset.eventId = eventId;
  return node;
}
function roundCompareLoading(section, message) {
  const body = section.querySelector(".round-compare-body");
  if (body) body.replaceChildren(el("p", "hint round-compare-loading", message || "正在读取轮次对照…"));
}
function loadRoundCompare(task, section, selection) {
  const seq = ++roundCompareRequestSeq;
  const query = {};
  if (selection && Number.isInteger(selection.fromRound)) query.fromRound = selection.fromRound;
  if (selection && Number.isInteger(selection.toRound)) query.toRound = selection.toRound;
  roundCompareLoading(section, selection
    ? "正在读取第 " + selection.fromRound + " 轮 → 第 " + selection.toRound + " 轮对照…"
    : "正在读取轮次对照…");
  api("tasks/compare", { workId: state.work?.id || task.workId, id: task.id, query }).then((data) => {
    if (seq !== roundCompareRequestSeq) return;
    if (!(state.detail && state.detail.id === task.id && state.detail.workId === task.workId)) return;
    const live = roundCompareLiveSection(task);
    if (!live) return;
    roundCompareSelections[roundCompareKey(task)] = {
      fromRound: data.fromRound, toRound: data.toRound, taskRound: task.round,
    };
    renderRoundCompareInto(live, task, data);
  }).catch((error) => {
    if (seq !== roundCompareRequestSeq) return;
    if (!(state.detail && state.detail.id === task.id && state.detail.workId === task.workId)) return;
    const live = roundCompareLiveSection(task);
    if (!live) return;
    if (error.status === 400 && selection) {
      delete roundCompareSelections[roundCompareKey(task)];
      loadRoundCompare(task, live, null);
      return;
    }
    const body = live.querySelector(".round-compare-body");
    if (body) body.replaceChildren(el("p", "error round-compare-error", "读取轮次对照失败：" + (error.message || "服务暂时不可用")));
  });
}
function roundCompareStateChips(comparison) {
  const wrap = group("row round-compare-chips");
  const st = comparison.state || {};
  if (st.singleRound) wrap.append(chip("单轮：无上一轮可对照", "files"));
  else wrap.append(chip("第 " + comparison.fromRound + " 轮 → 第 " + comparison.toRound + " 轮", "todo"));
  if (st.adjacent && !st.singleRound) wrap.append(chip("相邻轮", ""));
  if (st.historical) wrap.append(chip("历史轮次只读", "priority"));
  if (st.repeatedReturns) wrap.append(chip("重复退回 " + (st.returnCount || 0) + " 次", "priority"));
  if (st.archived) wrap.append(chip("已归档 · 只读", ""));
  if (st.legacyUnstructured) wrap.append(chip("旧任务原文 · 未关联", "files"));
  if (st.noAttachments) wrap.append(chip(st.noTaskFiles ? "无附件" : "无已绑定附件证据", "files"));
  else wrap.append(chip("附件 " + (comparison.attachments?.referencedFileCount || 0) + " 项", "todo"));
  return wrap;
}
function roundCompareNoticeList(comparison) {
  const note = comparison.structure?.note || "";
  const notices = [...new Set((comparison.state?.notices || []).filter((text) => text !== note))];
  if (!notices.length) return null;
  const wrap = el("details", "round-compare-notices");
  wrap.append(el("summary", "", "状态说明（" + notices.length + "）"));
  const body = group("round-compare-notices-body");
  for (const notice of notices) body.append(el("p", "round-compare-notice", notice));
  wrap.append(body);
  return wrap;
}
function roundCompareControls(section, task, comparison) {
  const rounds = (comparison.availableRounds || []).map((entry) => entry.round).filter((round) => Number.isInteger(round));
  if (!rounds.length) return null;
  const controls = group("round-compare-controls");
  const optionText = (round) => "第 " + round + " 轮" +
    (round === comparison.taskRound ? "（当前）" : round < comparison.taskRound ? "（历史）" : "");
  const fromLabel = el("label", "round-compare-select");
  fromLabel.append("对照起点");
  const fromSel = el("select");
  fromSel.id = "rc-from";
  fromSel.dataset.role = "from-round";
  for (const round of rounds) fromSel.add(new Option(optionText(round), String(round)));
  fromSel.value = String(comparison.fromRound);
  fromLabel.append(fromSel);
  const toLabel = el("label", "round-compare-select");
  toLabel.append("目标轮次");
  const toSel = el("select");
  toSel.id = "rc-to";
  toSel.dataset.role = "to-round";
  for (const round of rounds) toSel.add(new Option(optionText(round), String(round)));
  toSel.value = String(comparison.toRound);
  toLabel.append(toSel);
  const errorBox = el("p", "error round-compare-error");
  errorBox.setAttribute("role", "status");
  const apply = () => {
    const from = Number(fromSel.value);
    const to = Number(toSel.value);
    if (!Number.isInteger(from) || !Number.isInteger(to)) {
      errorBox.textContent = "请选择有效轮次。";
      return;
    }
    if (from > to) {
      errorBox.textContent = "对照起点不能晚于目标轮次，请重新选择。";
      return;
    }
    errorBox.textContent = "";
    roundCompareSelections[roundCompareKey(task)] = { fromRound: from, toRound: to, taskRound: task.round };
    loadRoundCompare(task, section, { fromRound: from, toRound: to });
  };
  fromSel.onchange = apply;
  toSel.onchange = apply;
  const actions = group("row round-compare-actions");
  actions.append(button("查看对照", "secondary small round-compare-apply", apply));
  actions.append(button("当前相邻轮", "link round-compare-quick-adjacent", () => {
    const current = comparison.taskRound;
    const prev = rounds.filter((round) => round < current).pop() ?? current;
    fromSel.value = String(prev);
    toSel.value = String(current);
    apply();
  }));
  const hint = el("p", "hint", "可选相邻轮或任意历史轮次；桌面并排对照，窄屏上下堆叠。");
  controls.append(fromLabel, toLabel, actions, hint, errorBox);
  return controls;
}
function roundCompareDownloadButton(task, comparison, ev) {
  const file = (comparison.files || []).find((entry) => entry.name === ev.name && entry.sha256 === ev.sha256)
    || (task.files || []).find((entry) => entry.name === ev.name && entry.sha256 === ev.sha256);
  if (!file) return el("span", "muted-small round-compare-missing", "无可用下载（证据缺失或已换版）");
  return button("下载附件", "link round-compare-download", () => run(null, async () => {
    await downloadWorkFile(file);
    notify("已开始下载 " + file.name);
  }));
}
function roundCompareAttachmentChange(item, ev, phase) {
  if (phase !== "current") return null;
  const list = item.attachments?.current || [];
  return list.find((entry) => entry.name === ev.name && entry.sha256 === ev.sha256 && (entry.eventId || "") === (ev.eventId || ""))
    || list.find((entry) => entry.name === ev.name && entry.sha256 === ev.sha256) || null;
}
function roundCompareEvidenceNode(task, comparison, item, ev, phase) {
  const wrap = group("round-compare-evidence");
  const kind = ev.type || ev.role || "";
  wrap.dataset.evidenceType = kind;
  if (kind === "file") {
    const change = roundCompareAttachmentChange(item, ev, phase);
    const head = group("row round-compare-evidence-head");
    head.append(el("strong", "", "附件 " + (ev.serverName || ev.name || "")));
    const available = ev.available !== false && !ev.missing;
    head.append(chip(available ? "可核验" : "证据缺失/已变更", available ? "done" : "priority"));
    if (change?.change) {
      head.append(chip(roundCompareChangeLabel(change.change), change.change === "missing" ? "priority" : "files"));
    }
    wrap.append(head);
    wrap.append(el("p", "hint round-compare-file-source", roundCompareFileSourceText(ev)));
    if (change?.relation) wrap.append(el("p", "hint", "变化说明：" + roundCompareRelationLabel(change.relation)));
    if (change?.matched) {
      const matchedName = change.matched.name || change.matched.serverName || "";
      if (change.change === "same_name_changed") {
        wrap.append(el("p", "hint", "对比上轮同源文件：" + matchedName + " · SHA-256 " + shortDigest(change.matched.sha256 || "")));
      } else if (change.change === "same_content") {
        wrap.append(el("p", "hint", "对比上轮文件：" + matchedName + " · 内容相同（" +
          (change.relation === "different_name_same_content" ? "不同名" : "同源") + "）"));
      }
    }
    if (change?.change === "new") wrap.append(el("p", "hint", "新增附件：上轮没有同源或同内容文件。"));
    if (change?.change === "missing") wrap.append(el("p", "hint", "证据缺失：文件不存在或 SHA-256 与旧记录不一致，不能冒充旧证据。"));
    const details = [];
    if (ev.sha256) details.push("SHA-256 " + shortDigest(ev.sha256));
    if (Number.isFinite(ev.bytes)) details.push(formatBytes(ev.bytes));
    if (details.length) wrap.append(el("p", "hint", details.join(" · ")));
    if (ev.note) wrap.append(el("p", "hint", "说明：" + ev.note));
    const row = group("row round-compare-evidence-actions");
    if (available && ev.downloadUrl) row.append(roundCompareDownloadButton(task, comparison, ev));
    else row.append(el("span", "muted-small round-compare-missing", "无可用下载（证据缺失或已换版）"));
    if (row.childNodes.length) wrap.append(row);
    return wrap;
  }
  const head = group("row round-compare-evidence-head");
  head.append(el("strong", "", (kind === "report" ? "报告证据" : "事件证据") + " · 第 " + (ev.eventRound ?? ev.expectedRound ?? "?") + " 轮"));
  head.append(chip(ev.available === false || ev.missing ? "证据缺失/事件不可核验" : "可核验", ev.available === false || ev.missing ? "priority" : "done"));
  wrap.append(head);
  if (ev.eventId) wrap.append(el("p", "hint", "事件 ID " + String(ev.eventId).slice(0, 8) + " …"));
  if (ev.note) wrap.append(el("p", "hint", "说明：" + ev.note));
  if (ev.record?.text) wrap.append(el("p", "hint", "原记录摘要：" + String(ev.record.text).slice(0, 80)));
  if (ev.eventId) wrap.append(roundCompareEventButton(task, ev.eventId));
  return wrap;
}
function roundCompareReasonLine(task, reason) {
  const box = group("round-compare-reason-line");
  const head = group("row");
  head.append(chip(reason.source === "decision" ? "裁决退回" : "评审意见", "priority"));
  head.append(el("span", "muted-small", (reason.author || "") + " · " + roundCompareTime(reason.at)));
  if (reason.eventId) head.append(roundCompareEventButton(task, reason.eventId));
  box.append(head);
  box.append(el("p", "round-compare-text", reason.text || "（无原因文本）"));
  return box;
}
function roundCompareSideNode(task, comparison, item, side, phase) {
  const box = group("round-compare-side " + phase);
  box.dataset.phase = phase;
  const round = side?.round ?? (phase === "previous" ? comparison.fromRound : comparison.toRound);
  const heading = side?.singleRound
    ? "第 " + round + " 轮 · 无上一轮记录"
    : phase === "previous"
      ? "第 " + round + " 轮退回意见与记录"
      : "第 " + round + " 轮回应、验证与证据";
  box.append(el("h4", "", heading));
  if (!side || side.exists === false) {
    const note = side?.singleRound
      ? "单轮任务无上一轮记录，不能制作前后对照。"
      : (side?.note || "该轮尚无该条目记录。");
    box.append(el("p", "hint round-compare-empty-side", note));
    return box;
  }
  if (side.carried) {
    box.append(chip("沿用第 " + (side.carriedFromRound ?? "?") + " 轮通过", "done"));
    if (side.sourceRound && side.sourceRound !== round) {
      box.append(el("p", "hint", "来源记录轮次：第 " + side.sourceRound + " 轮（原证据与裁决来源保留）"));
    }
  }
  if (phase === "previous" && side.returnFeedback?.returned) {
    const feedback = group("round-compare-feedback");
    feedback.append(el("strong", "", "上轮退回意见（结构化记录）"));
    for (const reason of side.returnFeedback.reasons || []) feedback.append(roundCompareReasonLine(task, reason));
    if (!(side.returnFeedback.reasons || []).length) {
      feedback.append(el("p", "hint", "上轮退回记录没有结构化原因文本；不按关键词推断。"));
    }
    box.append(feedback);
  }
  if (side.decision) {
    const decision = side.decision;
    const record = group("round-compare-record round-compare-decision");
    const head = group("row");
    head.append(el("strong", "", "原裁决：" + roundCompareVerdictLabel(decision.verdict)));
    head.append(el("span", "muted-small", "第 " + (decision.round ?? round) + " 轮 · " + (decision.author || "") + " · " + roundCompareTime(decision.at)));
    if (decision.eventId) head.append(roundCompareEventButton(task, decision.eventId));
    record.append(head);
    record.append(el("p", "round-compare-text", decision.reason || "（无说明）"));
    box.append(record);
  }
  if ((side.reviewComments || []).length) {
    const comments = group("round-compare-comments");
    comments.append(el("strong", "", "原评审意见"));
    for (const comment of side.reviewComments) {
      const row = group("round-compare-comment");
      const head = group("row");
      head.append(el("span", "muted-small", (comment.author || "") + "（" + (comment.verdict ? roundCompareVerdictLabel(comment.verdict) : "意见") + "）· " + roundCompareTime(comment.at)));
      if (comment.eventId) head.append(roundCompareEventButton(task, comment.eventId));
      row.append(head);
      row.append(el("p", "round-compare-text", comment.comment || ""));
      comments.append(row);
    }
    box.append(comments);
  }
  if (side.response) {
    const response = side.response;
    const block = group("round-compare-response");
    const head = group("row");
    head.append(el("strong", "", "回应（第 " + (response.round ?? round) + " 轮 · " + (response.author || "") + "）"));
    if (response.eventId) head.append(roundCompareEventButton(task, response.eventId));
    block.append(head);
    block.append(el("p", "round-compare-text", response.text || ""));
    const evidenceList = group("round-compare-evidence-list");
    const evidence = response.evidence || [];
    if (!evidence.length) evidenceList.append(el("p", "hint round-compare-no-evidence", "有效证据：无（本轮回应未附证据）"));
    else {
      for (const itemEvidence of evidence) {
        evidenceList.append(roundCompareEvidenceNode(task, comparison, item, itemEvidence, phase));
      }
    }
    block.append(evidenceList);
    const summary = response.evidenceSummary;
    if (summary) {
      block.append(el("p", "hint round-compare-evidence-summary",
        "证据核对：" + (summary.note || "") + " · 可核验 " + (summary.availableCount ?? 0) +
        " / 共 " + (summary.count ?? 0) + (summary.missingCount ? " · 缺失 " + summary.missingCount : "")));
    }
    box.append(block);
  } else {
    const status = item.comparisonStatus || item.status;
    const message = phase === "current"
      ? (status === "unresponded" ? "本轮未回应：未提交该条目回应。" : "本轮暂无响应记录。")
      : "上轮无回应记录。";
    box.append(el("p", "hint round-compare-no-response", message));
  }
  if (side.reportRecord) {
    const report = side.reportRecord;
    const row = group("row round-compare-report-record");
    row.append(el("strong", "", "原始报告记录"));
    row.append(el("span", "muted-small", "第 " + (report.round ?? round) + " 轮 · " + (report.author || "") + " · " + roundCompareTime(report.createdAt)));
    if (report.eventId) row.append(roundCompareEventButton(task, report.eventId));
    box.append(row);
  }
  if (phase === "current") {
    const verify = group("round-compare-verification");
    verify.append(el("strong", "", "验证结果（仅核对记录）"));
    const note = side.verificationNote || item.verification?.verificationNote || "";
    const evidenceState = side.evidenceStatus || item.verification?.evidenceStatus || "";
    verify.append(el("p", "round-compare-text", (note || "暂无验证说明") + (evidenceState ? " · 证据状态：" + evidenceState : "")));
    const decisionNote = side.decisionNote || item.verification?.decisionNote || "";
    if (decisionNote) verify.append(el("p", "hint", decisionNote));
    box.append(verify);
  }
  return box;
}
function roundCompareOriginalRecordsNode(task, records, title) {
  const details = el("details", "round-compare-original-records");
  details.append(el("summary", "", (title || "条目原记录") + "（" + records.length + " 条）"));
  const list = group("round-compare-original-list");
  for (const record of records) {
    const row = group("row round-compare-original-row");
    row.append(chip(eventNames[record.type] || record.type || "记录", ""));
    row.append(el("span", "muted-small", "第 " + (record.round ?? "?") + " 轮 · " + (record.author || "") + " · " + roundCompareTime(record.createdAt)));
    if (record.verdict) row.append(chip(roundCompareVerdictLabel(record.verdict), ""));
    row.append(roundCompareEventButton(task, record.eventId || record.id));
    list.append(row);
    if (record.text) list.append(el("p", "round-compare-text", record.text));
    if (record.exists === false) list.append(el("p", "hint", record.note || "原记录未找到。"));
  }
  details.append(list);
  return details;
}
function roundCompareItemAttachmentsNode(item) {
  const att = item.attachments || {};
  const box = group("round-compare-item-attachments");
  box.append(el("strong", "", "附件核对"));
  const counts = [
    ["新增", (att.new || []).length],
    ["相同内容", (att.sameContent || []).length],
    ["同名内容变化", (att.sameNameChanged || []).length],
    ["不同名相同内容", (att.differentNameSameContent || []).length],
    ["证据缺失", (att.missing || []).length],
  ];
  const row = group("row round-compare-attachment-counts");
  for (const [label, count] of counts) {
    row.append(chip(label + " " + count, count && label === "证据缺失" ? "priority" : count ? "files" : ""));
  }
  box.append(row);
  if (att.evidenceMissing) {
    box.append(el("p", "hint round-compare-missing-reason", "证据核对提示：" + (att.missingReason || "本轮缺少有效证据")));
  } else if (!(att.previous || []).length && !(att.current || []).length) {
    box.append(el("p", "hint", "本条无附件证据。"));
  }
  return box;
}
function roundCompareItemNode(task, comparison, item) {
  const status = item.comparisonStatus || item.status;
  const card = group("round-compare-item");
  card.dataset.itemId = item.id;
  card.dataset.status = status;
  const head = group("row round-compare-item-head");
  head.append(chip(item.id, "files"), el("strong", "", item.title),
    chip(roundCompareStatusLabel(status), roundCompareStatusChipType(status)));
  if (item.previousReturned) head.append(chip("上轮退回", "priority"));
  if (item.carried) head.append(chip("沿用第 " + (item.carriedFromRound ?? "?") + " 轮通过", "done"));
  head.append(chip("标准 v" + (item.standardVersion || 1), ""));
  card.append(head);
  card.append(el("p", "round-compare-criterion", "标准：" + (item.criterion || "")));
  card.append(el("p", "round-compare-reason", "对照状态：" + (item.statusReason || roundCompareStatusLabel(status))));
  const grid = group("round-compare-grid");
  grid.append(roundCompareSideNode(task, comparison, item, item.previous, "previous"));
  grid.append(roundCompareSideNode(task, comparison, item, item.current, "current"));
  card.append(grid);
  card.append(roundCompareItemAttachmentsNode(item));
  if ((item.originalRecords || []).length) {
    card.append(roundCompareOriginalRecordsNode(task, item.originalRecords, "条目原记录"));
  }
  return card;
}
function roundCompareRawRoundNode(task, roundData, label) {
  const box = group("round-compare-raw-round");
  const events = roundData?.events || [];
  box.append(el("h5", "", "第 " + (roundData?.round ?? "?") + " 轮" + (label ? " · " + label : "") + " · 原文 " + events.length + " 条"));
  if (!events.length) {
    box.append(el("p", "hint", "该轮没有事件记录。"));
    return box;
  }
  for (const event of events) {
    const item = group("round-compare-raw-event");
    const head = group("row");
    head.append(chip(eventNames[event.type] || event.type || "记录", ""));
    head.append(el("strong", "", event.author || ""));
    head.append(el("span", "muted-small", roundCompareTime(event.createdAt)));
    if (event.verdict) head.append(chip(roundCompareVerdictLabel(event.verdict), ""));
    head.append(roundCompareEventButton(task, event.id || event.eventId));
    item.append(head);
    const text = event.type === "status"
      ? ((statusNames[event.from] || event.from || "") + " → " + (statusNames[event.to] || event.to || ""))
      : (event.text || "");
    item.append(el("p", "round-compare-text", text));
    box.append(item);
  }
  return box;
}
function roundCompareRawSection(task, comparison) {
  const raw = comparison.rawRounds || {};
  const wrap = el("details", "round-compare-raw");
  wrap.open = true;
  const single = Boolean(comparison.state?.singleRound);
  wrap.append(el("summary", "", single
    ? "原记录与原文 · 第 " + comparison.toRound + " 轮（唯一轮次）"
    : "原记录与原文 · 第 " + comparison.fromRound + " 轮 / 第 " + comparison.toRound + " 轮"));
  const grid = group("round-compare-raw-grid");
  if (single) grid.append(roundCompareRawRoundNode(task, raw.current, "当前"));
  else {
    grid.append(roundCompareRawRoundNode(task, raw.previous, "上轮"));
    grid.append(roundCompareRawRoundNode(task, raw.current, "本轮"));
  }
  wrap.append(grid);
  return wrap;
}
function roundCompareFilesSection(task, comparison) {
  const files = comparison.files || [];
  const wrap = group("round-compare-files");
  wrap.append(el("h4", "", "本任务有权附件（" + files.length + "）"));
  if (!files.length) {
    wrap.append(el("p", "hint", comparison.state?.noTaskFiles ? "本任务暂无附件。" : "暂无任务附件。"));
    return wrap;
  }
  wrap.append(el("p", "hint", "仅列出本任务绑定的附件；未按时间推断轮次归属，下载沿用现有签名下载校验。"));
  for (const file of files) {
    const row = group("row round-compare-file");
    const info = group("grow");
    info.append(el("strong", "", file.name));
    const bits = [formatBytes(file.bytes || 0), roundCompareTime(file.updatedAt)];
    if (file.uploadedBy?.name) bits.push(file.uploadedBy.name);
    info.append(el("small", "", bits.join(" · ")));
    info.append(el("p", "hint round-compare-file-source", roundCompareFileSourceText(file)));
    const linked = file.roundLinked
      ? "证据关联轮次：" + (file.linkedRounds || []).map((round) => "第 " + round + " 轮").join("、") +
        "（条目 " + [...new Set((file.evidenceLinks || []).map((link) => link.itemId))].join("、") + "）"
      : "未关联轮次（不按时间或名称尾号推断）";
    info.append(el("p", "hint", linked));
    if (file.sha256) info.append(el("p", "hint", "SHA-256 " + shortDigest(file.sha256)));
    row.append(info);
    row.append(button("下载", "secondary small round-compare-file-download", () => run(null, async () => {
      await downloadWorkFile(file);
      notify("已开始下载 " + file.name);
    })));
    wrap.append(row);
  }
  return wrap;
}
function renderRoundCompareInto(section, task, comparison) {
  const body = section.querySelector(".round-compare-body");
  if (!body) return;
  const st = comparison.state || {};
  section.dataset.taskId = task.id;
  section.dataset.fromRound = String(comparison.fromRound);
  section.dataset.toRound = String(comparison.toRound);
  section.dataset.singleRound = String(Boolean(st.singleRound));
  section.dataset.legacy = String(Boolean(st.legacyUnstructured));
  section.dataset.archived = String(Boolean(st.archived));
  section.dataset.noAttachments = String(Boolean(st.noAttachments));
  section.dataset.repeatedReturns = String(Boolean(st.repeatedReturns));
  section.dataset.items = String((comparison.items || []).length);
  const nodes = [roundCompareStateChips(comparison), roundCompareNoticeList(comparison)].filter(Boolean);
  const controls = roundCompareControls(section, task, comparison);
  if (controls) nodes.push(controls);
  if (st.legacyUnstructured) {
    const legacy = group("round-compare-legacy");
    legacy.append(el("h4", "", "旧任务按轮原文（未关联清单条目）"));
    legacy.append(el("p", "hint", comparison.structure?.note || "无法可靠关联时保留未关联，不根据关键词推断已修复。"));
    nodes.push(legacy);
  } else {
    const items = comparison.items || [];
    if (!items.length) nodes.push(el("p", "hint", "所选轮次没有可展示的清单条目。"));
    else {
      const list = group("round-compare-items");
      for (const item of items) list.append(roundCompareItemNode(task, comparison, item));
      nodes.push(list);
    }
  }
  nodes.push(roundCompareRawSection(task, comparison));
  nodes.push(roundCompareFilesSection(task, comparison));
  body.replaceChildren(...nodes);
}
function roundCompareSection(task) {
  const section = group("round-compare");
  section.id = "round-compare";
  section.dataset.taskId = task.id;
  const head = group("spread round-compare-head",
    el("h3", "", "轮次对照"),
    el("span", "muted-small", "只读 · 不产生系统裁决"));
  const body = group("round-compare-body");
  body.append(el("p", "hint round-compare-loading", "正在读取轮次对照…"));
  section.append(head, body);
  const key = roundCompareKey(task);
  const saved = roundCompareSelections[key];
  const selection = saved && saved.taskRound === task.round ? saved : null;
  loadRoundCompare(task, section, selection);
  return section;
}
function composerChecklistInputs(task) {
  const checklist = !isLongTask() && task.checklist ? task.checklist : null;
  const box = el("div", "compose-checklist");
  box.hidden = true;
  let kind = "";
  const render = () => {
    const show = Boolean(checklist) && ["report", "review", "decision"].includes(kind);
    box.hidden = !show;
    box.replaceChildren();
    if (!show) return;
    box.append(el("h4", "", "逐项" + (kind === "report" ? "回应与证据" : kind === "review" ? "评审意见" : "裁决结论") +
      "（" + task.checklist.items.filter((item) => item.active).length + " 个有效条目）"));
    for (const item of checklist.items.filter((entry) => entry.active)) {
      const row = group("compose-item");
      row.dataset.itemId = item.id;
      const head = group("compose-item-head",
        chip(item.id, "files"), el("strong", "", item.title),
        chip(checklistStatusLabel(item.status), item.status === "passed" ? "done" : ["revise", "needs_evidence", "failed"].includes(item.status) ? "priority" : ""));
      if (item.carried) head.append(chip("沿用第 " + (item.carriedFromRound ?? "?") + " 轮通过", "done"));
      row.append(head, el("p", "compose-item-note", "标准：" + item.criterion));
      if (kind === "report") {
        if (item.carried) {
          row.append(el("p", "compose-item-note", "已沿用上轮通过，本轮无需重报；原证据与裁决来源保留。"));
        } else {
          const response = el("textarea");
          response.className = "compose-item-response";
          response.rows = 2;
          response.placeholder = "本项回应（留空则本次不提交该项）";
          row.append(response);
          const evidence = group("compose-item-evidence");
          for (const file of (task.files || []).filter((file) => file.taskId === task.id)) {
            const label = el("label");
            const boxInput = el("input");
            boxInput.type = "checkbox";
            boxInput.className = "compose-item-file";
            boxInput.dataset.name = file.name;
            boxInput.dataset.sha256 = file.sha256 || "";
            boxInput.value = file.name;
            label.append(boxInput, "文件 " + file.name + (file.sha256 ? " · " + shortDigest(file.sha256) : ""));
            evidence.append(label);
          }
          for (const event of (task.events || []).filter((event) => event.round === task.round && !["edit", "status", "brief", "checklist"].includes(event.type))) {
            const label = el("label");
            const boxInput = el("input");
            boxInput.type = "checkbox";
            boxInput.className = "compose-item-event";
            boxInput.dataset.eventId = event.id;
            boxInput.value = event.id;
            label.append(boxInput, (eventNames[event.type] || event.type) + " · " + event.author + " · " + String(event.text || "").slice(0, 24));
            evidence.append(label);
          }
          const selfLabel = el("label");
          const selfBox = el("input");
          selfBox.type = "checkbox";
          selfBox.className = "compose-item-self";
          selfBox.value = "report";
          selfLabel.append(selfBox, "引用本报告正文（report）");
          evidence.append(selfLabel);
          row.append(evidence);
        }
      } else if (kind === "review") {
        const comment = el("textarea");
        comment.className = "compose-item-comment";
        comment.rows = 2;
        comment.placeholder = "本项评审意见（留空则不提交逐项意见）；最终结论仅由决策席作出";
        row.append(comment);
      } else if (kind === "decision") {
        if (item.carried) {
          row.append(el("p", "compose-item-note", "沿用第 " + (item.carriedFromRound ?? "?") + " 轮通过，无需重复裁决；原证据与裁决来源保留。"));
        } else {
          const select = el("select");
          select.className = "compose-item-verdict";
          select.append(new Option("选择逐项结论", ""), new Option("通过（pass）", "pass"),
            new Option("需重做（revise）", "revise"), new Option("未通过（fail）", "fail"));
          const reason = el("input");
          reason.type = "text";
          reason.className = "compose-item-reason";
          reason.placeholder = "本项说明（可选）";
          row.append(select, reason);
        }
      }
      box.append(row);
    }
  };
  return { box, update(nextKind) { kind = nextKind; render(); } };
}
function collectComposerChecklist(form, task, kind) {
  const checklist = !isLongTask() && task.checklist ? task.checklist : null;
  if (!checklist || !["report", "review", "decision"].includes(kind)) return undefined;
  const rows = [...form.querySelectorAll(".compose-item")];
  if (kind === "report") {
    const items = [];
    for (const row of rows) {
      const responseEl = row.querySelector(".compose-item-response");
      if (!responseEl) continue;
      const response = responseEl.value.trim();
      if (!response) continue;
      const evidence = [];
      for (const box of row.querySelectorAll(".compose-item-file:checked")) {
        evidence.push({ type: "file", name: box.dataset.name || "", sha256: box.dataset.sha256 || "" });
      }
      for (const box of row.querySelectorAll(".compose-item-event:checked")) {
        evidence.push({ type: "event", eventId: box.dataset.eventId || "" });
      }
      if (row.querySelector(".compose-item-self:checked")) evidence.push({ type: "report" });
      items.push({ itemId: row.dataset.itemId, response, evidence });
    }
    return items.length ? items : undefined;
  }
  if (kind === "review") {
    const items = [];
    for (const row of rows) {
      const commentEl = row.querySelector(".compose-item-comment");
      const comment = commentEl ? commentEl.value.trim() : "";
      if (comment) items.push({ itemId: row.dataset.itemId, comment });
    }
    return items.length ? items : undefined;
  }
  if (kind === "decision") {
    const items = [];
    for (const row of rows) {
      const select = row.querySelector(".compose-item-verdict");
      if (!select) continue;
      const verdict = select.value;
      if (!verdict) throw new Error("请为每个未沿用条目选择逐项结论（pass/revise/fail）。");
      const entry = { itemId: row.dataset.itemId, verdict };
      const reasonEl = row.querySelector(".compose-item-reason");
      if (reasonEl && reasonEl.value.trim()) entry.reason = reasonEl.value.trim();
      items.push(entry);
    }
    if (!items.length) throw new Error("验收清单任务须提交逐项结论。");
    return items;
  }
  return undefined;
}
function presenceSummary(presence) {
  const online = presence?.online ? "在线" : "离线";
  const seen = "最近在线 " + (presence?.lastSeenAt ? time(presence.lastSeenAt) : "未知");
  const poll = "最近查单 " + (presence?.lastPollAt ? time(presence.lastPollAt) : "未知");
  return online + " · " + seen + " · " + poll;
}
function boardResponsibilitySummary(tasks) {
  const groups = new Map();
  for (const task of tasks || []) {
    if (!Array.isArray(task.responsibleSeats) || !task.responsibleSeats.length) continue;
    const display = task.responsibleName || task.responsibleSeats.join("、");
    const step = task.nextStep || "";
    const key = display + "|" + step;
    const current = groups.get(key) || { display, step, count: 0 };
    current.count += 1;
    groups.set(key, current);
  }
  if (!groups.size) return "";
  return "当前责任席：" + [...groups.values()]
    .map((item) => item.display + (item.step ? "（" + item.step + "）" : "") + " " + item.count + " 项")
    .join("；");
}
const supervisionLabels = {
  pending_start: "待开工", stalled: "久无实质进度", waiting_dependency: "等前置",
  waiting_material: "等资料", waiting_review: "待评审", waiting_decision: "待裁决",
  healthy: "正常推进", blocked: "已阻塞", paused: "已暂停", ended: "已结单",
  archived: "已归档", timing_unknown: "时间未知",
};
const supervisionSeparatedOrder = ["healthy", "blocked", "paused", "ended", "archived", "timing_unknown"];
function supervisionDuration(ms) {
  if (!Number.isFinite(ms) || ms < 0) return "未知";
  if (ms < 60000) return Math.round(ms / 1000) + " 秒";
  const minutes = ms / 60000;
  return (Number.isInteger(minutes) ? String(minutes) : minutes.toFixed(1)) + " 分钟";
}
function supervisionTimingText(entry, thresholds) {
  if (!entry) return "";
  const thresholdText = "阈值 " + supervisionDuration(thresholds?.stalledAfterMs);
  const knownTime = (iso) => iso ? time(iso) : "未知";
  const knownAge = (ms) => Number.isFinite(ms) ? supervisionDuration(ms) : "未知";
  if (entry.category === "pending_start") {
    if (entry.waitingSinceAt && Number.isFinite(entry.waitingAgeMs)) {
      return "尚未开工 · 最近真实进度/交付：未知 · 已等待 " + supervisionDuration(entry.waitingAgeMs) + "（自 " + time(entry.waitingSinceAt) + "）";
    }
    return "尚未开工 · 最近真实进度/交付：未知 · 等待时长未知";
  }
  if (entry.category === "stalled") {
    return "最近真实进度/交付：" + knownTime(entry.lastSubstantiveAt) + " · 已停滞 " +
      knownAge(entry.elapsedMs) + "（" + thresholdText + "）";
  }
  if (entry.category === "waiting_dependency") {
    return entry.waitingSinceAt
      ? "等待前置满足 · 已等待 " + knownAge(entry.waitingAgeMs) + "（自 " + time(entry.waitingSinceAt) + "）"
      : "等待前置满足 · 等待时间未知";
  }
  if (entry.category === "waiting_material") {
    return entry.waitingSinceAt
      ? "资料请求待回复 · 已等待 " + knownAge(entry.waitingAgeMs) + "（最早请求 " + time(entry.waitingSinceAt) + "）"
      : "资料请求待回复 · 请求时间未知";
  }
  if (entry.category === "waiting_review" || entry.category === "waiting_decision") {
    const label = entry.category === "waiting_review" ? "报告交付" : "等待裁决";
    const since = entry.lastDeliveryAt || entry.waitingSinceAt;
    return label + "：" + knownTime(since) + " · 已等待 " + knownAge(entry.waitingAgeMs);
  }
  if (entry.timingKnown === false && entry.started) return "已开工但最近真实进度/交付时间未知";
  if (entry.started) {
    return "最近真实进度/交付：" + knownTime(entry.lastSubstantiveAt) + " · 已过 " +
      knownAge(entry.elapsedMs) + "（" + thresholdText + "）";
  }
  if (["ended", "archived", "paused", "blocked"].includes(entry.category)) {
    return entry.started
      ? "当前轮负责人已开工，最近真实进度/交付：" + knownTime(entry.lastSubstantiveAt)
      : "当前轮负责人真实进度/交付：未知（未检测到开工记录）";
  }
  return "时间未知";
}
function supervisionDependencyBrief(dep) {
  const condition = dep.condition === "accepted" ? "验收通过才能开始" : "报告提交即可开始";
  const round = dep.round ? "第 " + dep.round + " 轮" : "不指定轮次";
  const current = Number.isInteger(dep.currentRound) ? "当前第 " + dep.currentRound + " 轮" : "当前轮未知";
  return (dep.title || dep.taskId) + "（" + condition + " · " + round + " · " + current + " · " +
    (dep.satisfied ? "已满足" : "未满足") + "）";
}
function supervisionEntryMatches(entry, filters) {
  const f = filters || {};
  if (f.workId && entry.workId !== f.workId) return false;
  if (f.seat) {
    let workId = "";
    let seatId = f.seat;
    if (f.seat.includes("::")) {
      const parts = f.seat.split("::");
      workId = parts[0] || "";
      seatId = parts[1] || "";
    }
    if (workId && entry.workId !== workId) return false;
    if (!Array.isArray(entry.responsibleSeats) || !entry.responsibleSeats.includes(seatId)) return false;
  }
  if (f.status) {
    if (f.status === "leftover") {
      if (!(entry.leftoverRequests > 0)) return false;
    } else if (f.status.startsWith("category:")) {
      if (entry.category !== f.status.slice(9)) return false;
    } else if (f.status.startsWith("status:")) {
      if (entry.status !== f.status.slice(7)) return false;
    } else if (entry.category !== f.status && entry.status !== f.status) {
      return false;
    }
  }
  return true;
}
function supervisionTaskHref(entry, filters) {
  let url;
  try { url = new URL(location.href); } catch { url = new URL("/agent", location.origin); }
  url.searchParams.set("workId", entry.workId);
  url.searchParams.set("taskId", entry.taskId);
  url.searchParams.set("supFrom", "1");
  const f = filters || {};
  const pairs = [["supWork", f.workId], ["supSeat", f.seat], ["supStatus", f.status]];
  for (const [key, value] of pairs) {
    if (value) url.searchParams.set(key, value);
    else url.searchParams.delete(key);
  }
  if (!url.hash) url.hash = "#manage";
  return url.pathname + url.search + url.hash;
}
function readTaskUrl() {
  try {
    const url = new URL(location.href);
    const values = url.searchParams.getAll("taskId");
    if (values.length !== 1) return null;
    const value = values[0].trim();
    return value || null;
  } catch { return null; }
}
function readSupervisionReturn() {
  try {
    const url = new URL(location.href);
    if (url.searchParams.get("supFrom") !== "1") return null;
    return {
      workId: url.searchParams.get("supWork") || "",
      seat: url.searchParams.get("supSeat") || "",
      status: url.searchParams.get("supStatus") || "",
    };
  } catch { return null; }
}
function supervisionFilterStatusText(status) {
  if (!status) return "";
  if (status === "leftover") return "遗留未答请求";
  if (status.startsWith("category:")) return supervisionLabels[status.slice(9)] || status.slice(9);
  if (status.startsWith("status:")) return statusNames[status.slice(7)] || status.slice(7);
  return supervisionLabels[status] || status;
}
function supervisionCard(entry, data) {
  const card = el("article", "sup-card");
  card.dataset.workId = entry.workId;
  card.dataset.taskId = entry.taskId;
  card.dataset.category = entry.category;
  const title = el("strong", "sup-card-title", entry.title);
  const head = group("sup-card-head", title, chip(statusNames[entry.status] || entry.status, entry.status));
  card.append(
    el("p", "sup-card-work", entry.workName + (entry.workMode === "long_task" ? " · 接力" : "") + (entry.workArchived ? " · 已归档" : "")),
    head,
  );
  const badges = el("div", "sup-badges");
  badges.append(chip("第 " + entry.round + " 轮", entry.round > 1 ? "priority" : ""));
  if (entry.reworked) badges.append(chip("退回后新一轮", "priority"));
  if (entry.category !== "stalled" && entry.stalled) badges.append(chip("也已达停滞阈值", "priority"));
  if (entry.reassigned) badges.append(chip("已改派", "files"));
  if (entry.openRequests > 0) badges.append(chip("待回复请求 " + entry.openRequests, "todo"));
  if (entry.leftoverRequests > 0) badges.append(chip("遗留未答 " + entry.leftoverRequests + "（不可回复）", "blocked"));
  card.append(badges);
  card.append(el("p", "sup-meta", "责任席：" + (entry.responsibleName || "无") +
    (entry.openRequestTargets?.length && entry.category === "waiting_material" ? " · 待回复：" + entry.openRequestTargets.join("、") : "")));
  card.append(el("p", "sup-nextStep", entry.nextStep || "—"));
  const timing = el("p", "sup-timing" + (entry.category === "stalled" || entry.stalled ? " is-stalled" : ""),
    supervisionTimingText(entry, data.thresholds));
  if (entry.lastSubstantiveAt) timing.title = "最近真实进度/交付 " + entry.lastSubstantiveAt;
  if (entry.waitingSinceAt) timing.title = (timing.title ? timing.title + " · " : "") + "等待起点 " + entry.waitingSinceAt;
  card.append(timing);
  if (Array.isArray(entry.dependsOn) && entry.dependsOn.length) {
    card.append(el("p", "sup-deps", "前置条件：" + entry.dependsOn.map(supervisionDependencyBrief).join("；")));
  }
  const link = el("a", "secondary small sup-jump", "定位任务");
  link.href = supervisionTaskHref(entry, supervisionState.filters);
  link.setAttribute("aria-label", "定位任务：" + entry.workName + " · " + entry.title);
  link.addEventListener("click", (event) => {
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    jumpToSupervisionTask(entry);
  });
  card.append(link);
  return card;
}
function renderSupervisionFilters(data) {
  const filters = supervisionState.filters;
  const workSelect = $("#sup-work");
  const workOptions = [new Option("全部 Work", "", false, !filters.workId)];
  for (const work of data.works || []) {
    const label = work.name + (work.mode === "long_task" ? "（接力）" : "") +
      (work.archived ? "（已归档）" : "") + " · " + work.attentionCount + " 项重点";
    workOptions.push(new Option(label, work.id, false, filters.workId === work.id));
  }
  if (filters.workId && !(data.works || []).some((work) => work.id === filters.workId)) {
    workOptions.push(new Option(filters.workId, filters.workId, false, true));
  }
  workSelect.replaceChildren(...workOptions);
  workSelect.value = filters.workId || "";
  const seatSelect = $("#sup-seat");
  const seatOptions = [new Option("全部责任席", "", false, !filters.seat)];
  let foundSeat = !filters.seat;
  for (const seat of data.seats || []) {
    const value = seat.workId + "::" + seat.seatId;
    const label = seat.workName + " · " + seat.display;
    seatOptions.push(new Option(label, value, false, filters.seat === value));
    if (filters.seat === value) foundSeat = true;
  }
  if (!foundSeat) seatOptions.push(new Option(filters.seat, filters.seat, false, true));
  seatSelect.replaceChildren(...seatOptions);
  seatSelect.value = filters.seat || "";
  const statusSelect = $("#sup-status");
  const statusOptions = [new Option("全部督办状态", "", false, !filters.status)];
  const counts = data.summary?.counts || {};
  const categoryGroup = document.createElement("optgroup");
  categoryGroup.label = "督办分类";
  for (const category of data.categories || []) {
    const option = new Option(category.label + "（" + (counts[category.key] ?? category.count ?? 0) + "）", "category:" + category.key);
    option.selected = filters.status === "category:" + category.key;
    categoryGroup.append(option);
  }
  statusOptions.push(categoryGroup);
  const separatedGroup = document.createElement("optgroup");
  separatedGroup.label = "正常与分隔任务";
  const sepCounts = data.summary?.separatedCounts || {};
  for (const key of supervisionSeparatedOrder) {
    const option = new Option((supervisionLabels[key] || key) + "（" + (sepCounts[key] ?? 0) + "）", "category:" + key);
    option.selected = filters.status === "category:" + key;
    separatedGroup.append(option);
  }
  const leftoverOption = new Option("遗留未答请求（" + (data.summary?.leftoverTasks ?? 0) + "）", "leftover");
  leftoverOption.selected = filters.status === "leftover";
  separatedGroup.append(leftoverOption);
  statusOptions.push(separatedGroup);
  const originalGroup = document.createElement("optgroup");
  originalGroup.label = "原始任务状态";
  for (const [key, label] of Object.entries(statusNames)) {
    const count = (data.items || []).filter((entry) => entry.status === key).length;
    const option = new Option(label + "（" + count + "）", "status:" + key);
    option.selected = filters.status === "status:" + key;
    originalGroup.append(option);
  }
  statusOptions.push(originalGroup);
  statusSelect.replaceChildren(...statusOptions);
  statusSelect.value = filters.status || "";
}
function renderSupervision() {
  ensureSupervisionSession();
  const data = supervisionState.data;
  const filters = supervisionState.filters;
  const errorBox = $("#sup-error");
  errorBox.textContent = supervisionState.error ? "加载跨 Work 督办失败：" + supervisionState.error : "";
  $("#sup-loading").hidden = !supervisionState.loading;
  if (!data) {
    $("#supervision-thresholds").textContent = "";
    for (const id of ["sup-work", "sup-seat", "sup-status", "sup-columns", "sup-separated", "sup-leftover"]) {
      const node = $("#" + id);
      if (node) node.replaceChildren();
    }
    $("#sup-leftover-wrap").hidden = true;
    $("#sup-empty").hidden = true;
    $("#sup-empty").textContent = "没有匹配的督办条目";
    $("#sup-matched").textContent = supervisionState.loading ? "正在读取…" : "";
    return;
  }
  const thresholds = data.thresholds || {};
  $("#supervision-thresholds").textContent =
    "久无实质进度阈值：" + supervisionDuration(thresholds.stalledAfterMs) +
    "（来源：" + (thresholds.source || "未知") + "；判定：" + (thresholds.comparison || "elapsedMs >= stalledAfterMs") + "）。" +
    (thresholds.timingRule || "") + " 生成时间：" + time(data.generatedAt);
  renderSupervisionFilters(data);
  const filtersActive = Boolean(filters.workId || filters.seat || filters.status);
  let matched = 0;
  let attention = 0;
  const columns = [];
  for (const category of data.categories || []) {
    const all = data.buckets?.[category.key] || [];
    const entries = all.filter((entry) => supervisionEntryMatches(entry, filters));
    matched += entries.length;
    attention += entries.length;
    const column = el("section", "sup-column");
    column.dataset.bucket = category.key;
    column.append(group("sup-column-head", el("h3", "", category.label),
      chip(entries.length + (filtersActive ? " / " + all.length : ""), entries.length ? "todo" : "")));
    column.append(el("p", "hint", category.description || ""));
    if (entries.length) {
      const cards = group("sup-cards");
      for (const entry of entries) cards.append(supervisionCard(entry, data));
      column.append(cards);
    } else {
      column.append(el("p", "sup-empty-col", "暂无"));
    }
    columns.push(column);
  }
  $("#sup-columns").replaceChildren(...columns);
  const separatedSections = [];
  for (const key of supervisionSeparatedOrder) {
    const all = data.separated?.[key] || [];
    const entries = all.filter((entry) => supervisionEntryMatches(entry, filters));
    matched += entries.length;
    const section = el("section", "sup-group");
    section.dataset.separated = key;
    section.append(group("sup-group-head", el("h4", "", supervisionLabels[key] || key),
      chip(entries.length + (filtersActive ? " / " + all.length : ""), "")));
    if (entries.length) {
      const cards = group("sup-cards");
      for (const entry of entries) cards.append(supervisionCard(entry, data));
      section.append(cards);
    } else {
      section.append(el("p", "sup-empty-col", "暂无"));
    }
    separatedSections.push(section);
  }
  $("#sup-separated").replaceChildren(...separatedSections);
  const leftover = (data.leftover || []).filter((entry) => supervisionEntryMatches(entry, filters));
  $("#sup-leftover-wrap").hidden = leftover.length === 0;
  if (leftover.length) {
    const cards = group("sup-cards");
    for (const entry of leftover) cards.append(supervisionCard(entry, data));
    $("#sup-leftover").replaceChildren(cards);
  } else $("#sup-leftover").replaceChildren();
  $("#sup-empty").hidden = matched > 0;
  $("#sup-matched").textContent = "显示 " + matched + " / " + (data.summary?.taskCount ?? (data.items || []).length) +
    " 条 · 六列督办重点 " + attention + " / " + (data.summary?.attentionCount ?? 0) + " 条" +
    (filtersActive ? " · 已按条件筛选" : " · 未筛选") +
    " · 遗留未答请求 " + (data.summary?.leftoverRequests ?? 0) + " 条（不计等资料）";
}
function supervisionResponseStale(epoch, requestId, session) {
  return epoch !== supervisionEpoch || requestId !== supervisionRequestSeq ||
    session !== supervisionSessionKey() || !isAdmin();
}
async function loadSupervision() {
  if (!isAdmin()) {
    ensureSupervisionSession();
    return;
  }
  const epoch = supervisionEpoch;
  const requestId = ++supervisionRequestSeq;
  const session = supervisionSessionKey();
  supervisionState.loading = true;
  supervisionState.error = "";
  renderSupervision();
  try {
    const data = await api("supervision");
    if (supervisionResponseStale(epoch, requestId, session)) {
      if (epoch !== supervisionEpoch || session !== supervisionSessionKey() || !isAdmin()) {
        ensureSupervisionSession();
      }
      return;
    }
    supervisionState.data = data;
    supervisionState.session = session;
    supervisionState.loading = false;
    supervisionState.error = "";
    renderSupervision();
  } catch (error) {
    if (supervisionResponseStale(epoch, requestId, session)) {
      if (epoch !== supervisionEpoch || session !== supervisionSessionKey() || !isAdmin()) {
        ensureSupervisionSession();
      }
      return;
    }
    supervisionState.data = null;
    supervisionState.session = "";
    supervisionState.loading = false;
    supervisionState.error = error?.message || "请求失败";
    supervisionState.filters = { workId: "", seat: "", status: "" };
    renderSupervision();
  }
}
function openSupervision(initialFilters) {
  if (!isAdmin()) {
    resetSupervisionState();
    notify("仅管理员可以查看跨 Work 督办汇总。", true);
    return;
  }
  const filters = initialFilters || {};
  supervisionState.filters = {
    workId: filters.workId || "",
    seat: filters.seat || "",
    status: filters.status || "",
  };
  const modal = $("#supervision-modal");
  if (!modal.open) openDialog(modal);
  renderSupervision();
  loadSupervision();
}
async function jumpToSupervisionTask(entry) {
  const modal = $("#supervision-modal");
  if (modal.open) closeDialogForNavigation(modal);
  if (modal.contains($("#notice"))) document.body.append($("#notice"));
  const filters = { ...supervisionState.filters };
  let url;
  try { url = new URL(location.href); } catch { url = new URL("/agent", location.origin); }
  url.searchParams.set("workId", entry.workId);
  url.searchParams.set("taskId", entry.taskId);
  url.searchParams.set("supFrom", "1");
  for (const [key, value] of [["supWork", filters.workId], ["supSeat", filters.seat], ["supStatus", filters.status]]) {
    if (value) url.searchParams.set(key, value);
    else url.searchParams.delete(key);
  }
  if (!url.hash) url.hash = "#manage";
  const target = url.pathname + url.search + url.hash;
  try {
    history.pushState({ __boardWork: entry.workId, __supervisionReturn: filters }, "", target);
  } catch { /* Restricted history keeps the jump working through sync. */ }
  state.urlError = null;
  $("#filter").value = "all";
  $("#search").value = "";
  await sync({ workId: entry.workId, taskId: entry.taskId });
  renderSupervisionReturn();
}
function renderSupervisionReturn() {
  const bar = $("#supervision-return");
  if (!bar) return;
  const filters = readSupervisionReturn();
  if (!filters || !isAdmin() || !state.work) {
    bar.hidden = true;
    bar.replaceChildren();
    return;
  }
  const bits = [];
  if (filters.workId) {
    const work = (state.works || []).find((item) => item.id === filters.workId);
    bits.push("Work：" + (work?.name || filters.workId));
  }
  if (filters.seat) {
    const parts = filters.seat.split("::");
    bits.push("责任席：" + (parts[parts.length - 1] || filters.seat));
  }
  if (filters.status) bits.push("状态：" + supervisionFilterStatusText(filters.status));
  bar.hidden = false;
  bar.replaceChildren(
    el("span", "", "来自跨 Work 督办" + (bits.length ? "（" + bits.join(" · ") + "）" : "")),
    button("返回督办筛选", "secondary small", () => openSupervision(filters)),
  );
}
$("#open-supervision").onclick = () => openSupervision();
$("#supervision-refresh").onclick = () => run($("#supervision-refresh"), loadSupervision, $("#sup-error"));
$("#sup-work").onchange = (event) => {
  supervisionState.filters.workId = event.target.value;
  renderSupervision();
};
$("#sup-seat").onchange = (event) => {
  supervisionState.filters.seat = event.target.value;
  renderSupervision();
};
$("#sup-status").onchange = (event) => {
  supervisionState.filters.status = event.target.value;
  renderSupervision();
};
$("#sup-reset").onclick = () => {
  supervisionState.filters = { workId: "", seat: "", status: "" };
  renderSupervision();
};
const eventNames = {
  status: "状态", progress: "进度", report: "报告", note: "讨论", request: "索取资料",
  material: "提供资料", review: "评审", decision: "裁决", edit: "修改",
  pause: "暂停", resume: "恢复", close: "关闭", checkpoint: "进度", checklist: "清单", brief: "要求", relay: "接力",
  complete: "完成",
};
const verdictNames = { approve: "通过", changes: "建议修改", accept: "验收通过", revise: "退回修改", reject: "终止任务" };
const roles = { decision: "决策", reviewer: "评审", worker: "执行", source: "资料员", admin: "管理员", human: "人工" };
const presets = {
  joint: { title: "联合评审", detail: "1 决策 · 2 评审 · 1 执行", icon: "reviewer", counts: [2, 1, 0] },
  parallel: { title: "并行执行", detail: "1 决策 · 2 执行", icon: "worker", counts: [0, 2, 0] },
  research: { title: "只读调研", detail: "1 决策 · 1 资料员", icon: "source", counts: [0, 0, 1] },
};
const state = {
  token: "", identity: null, works: [], work: null, tasks: [], selected: null, detail: null,
  version: 0, busy: 0, syncing: false, lastSync: "", mode: "", invite: "", inviteSeat: "", origin: location.origin,
  urlError: null,
};
const supervisionState = {
  data: null, loading: false, error: "", session: "",
  filters: { workId: "", seat: "", status: "" },
};
let supervisionEpoch = 0;
let supervisionRequestSeq = 0;
function supervisionSessionKey() {
  return (state.token || "") + "|" + (state.identity?.role || "") + "|" + (state.identity?.id || "");
}
function clearSupervisionDom() {
  const thresholds = $("#supervision-thresholds");
  if (thresholds) thresholds.textContent = "";
  const errorBox = $("#sup-error");
  if (errorBox) errorBox.textContent = "";
  const matched = $("#sup-matched");
  if (matched) matched.textContent = "";
  const loading = $("#sup-loading");
  if (loading) loading.hidden = true;
  for (const id of ["sup-work", "sup-seat", "sup-status", "sup-columns", "sup-separated", "sup-leftover"]) {
    const node = $("#" + id);
    if (node) node.replaceChildren();
  }
  const leftoverWrap = $("#sup-leftover-wrap");
  if (leftoverWrap) leftoverWrap.hidden = true;
  const empty = $("#sup-empty");
  if (empty) {
    empty.hidden = true;
    empty.textContent = "没有匹配的督办条目";
  }
  const modal = $("#supervision-modal");
  if (modal) modal.scrollTop = 0;
}
function resetSupervisionState() {
  supervisionEpoch++;
  supervisionRequestSeq++;
  supervisionState.data = null;
  supervisionState.session = "";
  supervisionState.loading = false;
  supervisionState.error = "";
  supervisionState.filters = { workId: "", seat: "", status: "" };
  clearSupervisionDom();
  const bar = $("#supervision-return");
  if (bar) {
    bar.hidden = true;
    bar.replaceChildren();
  }
  const modal = $("#supervision-modal");
  if (modal?.open) closeDialogForNavigation(modal);
}
function ensureSupervisionSession() {
  const session = supervisionSessionKey();
  if (supervisionState.session && supervisionState.session !== session) {
    resetSupervisionState();
    return;
  }
  if (!isAdmin()) {
    const stale = supervisionState.data || supervisionState.session ||
      $("#supervision-thresholds")?.textContent ||
      $("#sup-columns")?.children.length || $("#sup-work")?.options?.length ||
      $("#sup-leftover")?.children.length;
    if (stale) resetSupervisionState();
  }
}
let streamAbort = null;
let streamWorkId = null;
let streamConnected = false;
let streamRetryTimer = null;
let pendingStreamSync = false;
let chatComposing = false;
const mobileLayout = window.matchMedia("(max-width: 920px)");
let layerSeq = 0;
let layerStack = [];
let pendingHistoryBacks = 0;
let mobileDetailLayer = null;
const draftsKey = "lan.board.drafts.v1";
const emptyDrafts = (workId = null) => ({ workId, chat: "", tasks: {} });
function readDrafts() {
  try {
    const parsed = JSON.parse(sessionStorage.getItem(draftsKey) || "null");
    if (parsed && typeof parsed === "object") {
      return {
        workId: typeof parsed.workId === "string" ? parsed.workId : null,
        chat: typeof parsed.chat === "string" ? parsed.chat : "",
        tasks: parsed.tasks && typeof parsed.tasks === "object" && !Array.isArray(parsed.tasks) ? parsed.tasks : {},
      };
    }
  } catch { /* Storage can be disabled; drafts stay in memory. */ }
  return emptyDrafts();
}
let drafts = readDrafts();
function saveDrafts() {
  try { sessionStorage.setItem(draftsKey, JSON.stringify(drafts)); } catch { /* In-memory only. */ }
}
function resetDrafts(workId = null) {
  drafts = emptyDrafts(workId);
  saveDrafts();
}
function ensureDrafts(workId) {
  const id = workId || null;
  if (drafts.workId !== id) resetDrafts(id);
  return drafts;
}
function clearTaskDraft(taskId) {
  if (!taskId || !drafts.tasks[taskId]) return;
  delete drafts.tasks[taskId];
  saveDrafts();
}
function taskDraftFor(task) {
  return task && drafts.workId === task.workId ? drafts.tasks[task.id] || null : null;
}
function saveTaskDraft(form, task) {
  if (!form || !task?.workId || !state.work || task.workId !== state.work.id) return;
  const store = ensureDrafts(task.workId);
  const data = {};
  for (const name of ["type", "target", "replyTo", "verdict", "text"]) {
    const field = form.elements[name];
    if (field) data[name] = field.value;
  }
  if (String(data.text || "").trim() || data.type) store.tasks[task.id] = data;
  else delete store.tasks[task.id];
  saveDrafts();
}
function applyTaskDraft(form, task, saved) {
  if (!saved) return;
  if (saved.type && task.actions.includes(saved.type)) {
    form.elements.type.value = saved.type;
    form.elements.type.onchange();
    for (const name of ["target", "replyTo", "verdict"]) {
      if (saved[name] && form.elements[name]) form.elements[name].value = saved[name];
    }
  } else if (saved.type) {
    form.elements.type.add(new Option("重新选择操作", "", true, true), 0);
    form.elements.type.onchange();
    form.querySelector(".error").textContent = "任务已更新，草稿保留。请重新选择操作类型后提交。";
  }
  if (saved.text !== undefined && form.elements.text) form.elements.text.value = saved.text;
  if (form.elements.text?.value) form.dataset.dirty = "yes";
}
const shortDigest = (value) => {
  const text = String(value || "");
  return text.length > 24 ? text.slice(0, 12) + "…" + text.slice(-8) : text;
};
const isAdmin = () => state.identity?.role === "admin";
const isLongTask = () => state.work?.mode === "long_task";
const taskStatusName = (task) => (isLongTask() ? longStatusNames : statusNames)[task.status] || task.status;
const mayCreate = () => !state.work?.archived && (isAdmin() || state.identity?.role === "decision");
const mayEditTask = () => !state.work?.archived && (isAdmin() || state.identity?.role === "decision");
const mayEditBrief = () => Boolean(state.work) &&
  (isAdmin() || (!state.work.archived &&
    (state.identity?.role === "decision" || (isLongTask() && state.identity?.role === "worker"))));
const storageKey = "lan.board.session.v2";
const themeKey = "lan.agent.theme";
const themeColors = { light: "#f5f6f8", dark: "#131417" };

let themeTransitionTimer = null;
function applyTheme(theme, animate = true) {
  const next = theme === "dark" ? "dark" : "light";
  if (animate) {
    document.documentElement.classList.add("theme-transition");
    clearTimeout(themeTransitionTimer);
    themeTransitionTimer = setTimeout(() => document.documentElement.classList.remove("theme-transition"), 220);
  }
  document.documentElement.dataset.theme = next;
  document.documentElement.style.colorScheme = next;
  document.querySelector('meta[name="theme-color"]')?.setAttribute("content", themeColors[next]);
  for (const button of document.querySelectorAll("#theme-toggle button")) {
    button.setAttribute("aria-pressed", String(button.dataset.theme === next));
  }
}

function initTheme() {
  let theme = "";
  try { theme = localStorage.getItem(themeKey) || ""; } catch { /* Storage can be disabled. */ }
  if (theme !== "light" && theme !== "dark") {
    theme = window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  }
  applyTheme(theme, false);
  for (const button of document.querySelectorAll("#theme-toggle button")) {
    button.onclick = () => {
      applyTheme(button.dataset.theme);
      try { localStorage.setItem(themeKey, button.dataset.theme); } catch { /* In-memory only. */ }
    };
  }
}

initTheme();

const layoutKey = "lan.board.layout.v1";
function readLayout() {
  try { return JSON.parse(localStorage.getItem(layoutKey) || "{}"); } catch { return {}; }
}
function applyLayout(layout = readLayout()) {
  $("#workspace").classList.toggle("rail-collapsed", Boolean(layout.railCollapsed));
  const listDefault = state.work?.mode === "long_task";
  const listCollapsed = layout.listCollapsed === undefined ? listDefault : Boolean(layout.listCollapsed);
  $("#board").classList.toggle("list-collapsed", listCollapsed);
  const railExpanded = !layout.railCollapsed;
  $("#collapse-rail").setAttribute("aria-expanded", String(railExpanded));
  $("#expand-rail").setAttribute("aria-expanded", String(railExpanded));
  $("#collapse-list").setAttribute("aria-expanded", String(!listCollapsed));
  $("#expand-list").setAttribute("aria-expanded", String(!listCollapsed));
}
function setLayout(patch) {
  const next = { ...readLayout(), ...patch };
  try { localStorage.setItem(layoutKey, JSON.stringify(next)); } catch { /* In-memory only. */ }
  applyLayout(next);
}
$("#collapse-rail").onclick = () => {
  setLayout({ railCollapsed: true });
  $("#expand-rail").focus();
};
$("#expand-rail").onclick = () => {
  setLayout({ railCollapsed: false });
  $("#collapse-rail").focus();
};
$("#collapse-list").onclick = () => {
  setLayout({ listCollapsed: true });
  $("#expand-list").focus();
};
$("#expand-list").onclick = () => {
  setLayout({ listCollapsed: false });
  $("#collapse-list").focus();
};
$("#rail").addEventListener("click", (event) => {
  if (window.innerWidth <= 920 || event.target !== event.currentTarget) return;
  if ($("#workspace").classList.contains("rail-collapsed")) setLayout({ railCollapsed: false });
});
document.querySelector(".list-pane").addEventListener("click", (event) => {
  if (window.innerWidth <= 920 || event.target !== event.currentTarget) return;
  if ($("#board").classList.contains("list-collapsed")) setLayout({ listCollapsed: false });
});
applyLayout();

const currentSeat = (id) => state.work?.seats.find((seat) => seat.id === id);
const seatName = (id) => {
  if (id === "admin") return "管理员";
  const seat = currentSeat(id);
  return seat ? seat.label + (seat.member ? " · " + seat.member.name : " · 待认领") : id;
};
const time = (date) => new Date(date).toLocaleString("zh-CN", {
  month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", hour12: false,
});
const formatBytes = (bytes) => {
  if (!Number.isFinite(bytes) || bytes < 0) return "";
  if (bytes < 1024) return bytes + " B";
  if (bytes < 1024 * 1024) return (bytes / 1024).toFixed(1).replace(/\.0$/, "") + " KB";
  if (bytes < 1024 * 1024 * 1024) return (bytes / (1024 * 1024)).toFixed(1).replace(/\.0$/, "") + " MB";
  return (bytes / (1024 * 1024 * 1024)).toFixed(2).replace(/\.?0+$/, "") + " GB";
};

function el(tag, className, value) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (value !== undefined) node.textContent = value;
  return node;
}

function group(className, ...children) {
  const box = el("div", className);
  box.append(...children);
  return box;
}

function icon(id) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("class", "icon");
  svg.setAttribute("aria-hidden", "true");
  const use = document.createElementNS(ns, "use");
  use.setAttribute("href", "#i-" + id);
  svg.append(use);
  return svg;
}

function button(text, classes, fn, glyph) {
  const b = el("button", classes);
  b.type = "button";
  if (glyph) b.append(icon(glyph));
  if (classes.includes("iconbtn")) {
    b.title = text;
    b.setAttribute("aria-label", text);
  } else b.append(text);
  b.onclick = fn;
  return b;
}

function chip(label, type = "") {
  return el("span", "chip " + type, label);
}

function empty(glyph, title, message) {
  return group("empty", icon(glyph), el("strong", "", title), el("p", "", message));
}

let noticeTimer;
function feedbackContainer() {
  return document.activeElement?.closest("dialog[open]") || document.querySelector("dialog[open]") || document.body;
}

function notify(text, bad = false) {
  const box = $("#notice");
  clearTimeout(noticeTimer);
  feedbackContainer().append(box);
  box.textContent = text;
  box.classList.toggle("bad", bad);
  box.hidden = false;
  noticeTimer = setTimeout(() => { box.hidden = true; }, bad ? 6500 : 3200);
}

async function copy(text, label, manual) {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    // LAN HTTP pages do not always expose navigator.clipboard.
    const focused = document.activeElement;
    const box = el("textarea", "copy-buffer");
    box.value = text;
    box.readOnly = true;
    feedbackContainer().append(box);
    box.focus({ preventScroll: true });
    box.select();
    let ok = false;
    try { ok = document.execCommand("copy"); } catch { /* Show manual copy below. */ }
    box.remove();
    focused?.focus({ preventScroll: true });
    if (!ok) {
      if (manual) return manual();
      showCopyFallback(text, label);
      return;
    }
  }
  notify(label + "已复制");
}

function showCopyFallback(text, label) {
  const dialog = $("#copy-modal");
  const box = $("#copy-text");
  if (!dialog || !box) {
    notify("自动复制不可用，请手动选择文本复制。", true);
    return;
  }
  $("#copy-title").textContent = "手动复制" + (label ? " · " + label : "");
  $("#copy-note").textContent = "自动复制不可用。文本仅在本页显示，关闭后清除；请全选复制，勿转发给无关成员。";
  box.value = text;
  if (!dialog.open) openDialog(dialog);
  box.focus({ preventScroll: true });
  box.select();
}

const maskInvite = (code) => {
  const value = String(code);
  if (value.length <= 8) return value;
  return value.slice(0, 4) + "••••" + value.slice(-4);
};

function onboardingPrompt() {
  return [
    "只走 HTTP。先读 " + state.origin + "/agent/doc（GET /agent/doc）。",
    '新成员用一次性码 POST /api/agent/invitations/preview 和 POST /api/agent/claim，受邀执行接力任务加 "start":true。保存自己的 Bearer 凭据，禁止泄露。已有身份跳过认领。',
    "GET /api/agent/me 核对身份，再 GET /api/agent/next。按 nextAction 只提交填好的 body。take 用于取得执行权，收到就核对后立即提交。空清单、上一位在线都不用等。",
    "接力用 POST /api/agent/action。首位为整个任务列清单，含下一位和交付验收。建完立即执行，已有清单接着做。开工、进展、耗时操作前后保存结果和下一步，按 nextReportBy 更新。每次读新模板继续。",
    "上传用 PUT /api/agent/files?name=编码后的文件名，发 application/octet-stream 原始字节。保存时把 file.name 放进 files 数组。",
    "从 alternatives 选动作。完成并继续用 finish_item，完成并换人用 finish_item_and_handoff，中途换人用 handoff，受阻用 block。交接后确认 relay.holder 已释放。全部验收后提交 finish，确认 status 为 done 且 report 已保存。",
    "普通协作按返回的任务接口执行。无动作时按提示等待。",
  ].join("\n");
}

function collabPrompt() {
  return [
    "只走 HTTP。先读 " + state.origin + "/agent/doc（GET /agent/doc），普通协作按任务接口执行，不用 take 或 /api/agent/action。",
    "新成员用一次性码 POST /api/agent/invitations/preview 核对 work.id，再 POST /api/agent/claim（普通协作不加 start）。保存自己的 Bearer 凭据，禁止泄露；已有身份跳过认领。",
    "GET /api/agent/me 核对身份，再 GET /api/agent/next；有 readFirst 先读 GET /api/agent/tasks?id=...，并核对 /api/agent/tasks 全部任务与本人待办。",
    "分派给你的任务和退回后的新轮在依赖满足时已授权：读详情后用 POST /api/agent/tasks/update 提交 progress 报开工并立即执行或续做，不需要用户或聊天再确认，也不需要 take。旧轮进度、心跳、附注、上传、改标题不算本轮开工。",
    "看 todos（全部可做项）、state 与 waiting（原因和如何恢复）；待回复和执行同单共存，回完继续。等待前置、阻塞、待评审/裁决、暂停、关闭、归档不要直接开工，条件满足后继续读 /next；等待不等于空闲。",
    "前置条件用 dependsOn 明确声明（condition=report 指定轮次交报告即可开始/测试，condition=accepted 必须裁决通过；同 Work、无环、不能依赖自己）；未满足时提交 progress/report 会被拒绝。",
    "交付用 POST /api/agent/tasks/update 的 append report，轮次按当前 round；上传用 PUT /api/agent/files?name=编码文件名（application/octet-stream 原始字节），保存时把 file.name 放进 files。",
    "AI 聊天只能 intent=ask；安排执行/确认执行仅限人工管理员，普通派工不需要聊天确认；心跳只表示在线，不会启动模型或写进度。",
  ].join("\n");
}

function relayPromptRole(task) {
  const board = task?.checklist;
  return task?.relay?.leg > 0 || task?.relay?.holder || board?.imported || board?.completed > 0 ||
    ["blocked", "in_progress"].includes(task?.status) || board?.items?.some((item) => item.status === "doing")
    ? "resume" : "first";
}

// Copy only the address and stable identifiers. The model gets fresh progress
// and the one operation it may perform from its own authenticated /next.
function relayPrompt(task, role) {
  const work = state.work;
  if (!["first", "resume"].includes(role) || work?.mode !== "long_task" || work.archived ||
      !task?.relay || !task.checklist || !task.id || task.workId !== work.id || task.id !== work.longTaskId ||
      !["pending", "in_progress", "blocked"].includes(task.status)) return "";
  const first = role === "first";
  return [
    first ? "你是第一位 AI。先列清单，再实际执行。"
          : "请接手并续做。不重建已有清单，不重做通过项。",
    "只用 HTTP。读 GET " + state.origin + "/agent/doc 的「首次接入」。",
    "1. 已有本任务 token 跳过认领。新成员用另发的码 POST /api/agent/invitations/preview 核对 work.id=" + work.id +
      "，相符再 POST /api/agent/claim" + (first ? ' 加 "start":true' : "") + "。缺码问我，token 保密。",
    "2. 带 Authorization: Bearer <token>，GET /api/agent/me，再 GET /api/agent/next 核对 taskId=" + task.id +
      "。不符或 nextAction=null 就停下反馈。读 instruction、brief、files。",
    "3. 从 nextAction 或 alternatives 选一个模板，保留预填值。只把 body 作为 JSON 发给 POST /api/agent/action。按新响应继续，409 重读 /api/agent/next。",
    first ? "4. 收到 take 先提交。取得执行权后读资料。create_plan 列整个任务的清单，逐项填 title 和 acceptance，含后续工作及最终验收。已有清单沿用，立即执行 current。"
          : "4. 核对 lastHandoff、lastProgress、current 和文件，检查未同步改动。收到 take 填 note 后提交，成功才从 current.next 续做。若要求 create_plan 先补全程清单。",
    "5. 每项先用 save_progress 报开工，成功再动手。result 写进度，next 写下一步。有进展、耗时操作前后再报，别超过 relay.nextReportBy。",
    "6. PUT /api/agent/files?name=编码文件名 上传原始字节，保存时把 file.name 放入 files。",
    "7. 卡住用 block。完成一步用 finish_item 加 evidence。限额前用 handoff，做完一步换人用 finish_item_and_handoff。确认 relay.holder 不再是你就停。",
    "8. 全部通过后复核成品，用 finish 提交 report。确认 status=done 且 report 已保存才算交付。",
  ].join("\n");
}

const promptLabels = { first: "复制首位 AI 提示词", resume: "复制接力 AI 提示词" };

function copyRelayPrompt(task, role) {
  const text = relayPrompt(state.detail, role);
  if (!text || task.id !== state.detail.id) return notify("任务状态已变，请刷新后再复制。", true);
  return copy(text, role === "first" ? "首位 AI 提示词" : "接力 AI 提示词",
    () => previewRelayPrompt(task, role, true));
}

function previewRelayPrompt(task, role, manual = false) {
  const dialog = $("#relay-prompt-modal");
  const box = $("#relay-prompt-text");
  const text = relayPrompt(state.detail, role);
  if (!text || task.id !== state.detail.id) return notify("任务状态已变，请刷新后再预览。", true);
  for (const key of ["first", "resume"]) {
    const tab = $("#preview-" + key);
    tab.setAttribute("aria-pressed", String(key === role));
    tab.onclick = () => previewRelayPrompt(task, key);
  }
  box.value = text;
  box.scrollTop = 0;
  $("#relay-prompt-help").textContent = manual
    ? "浏览器没有允许自动复制。已选中全文，请手动复制。"
    : "已填入当前任务和服务地址。提示词不含凭据，首次加入请另发一次性邀请码。";
  $("#copy-preview").textContent = promptLabels[role];
  $("#copy-preview").onclick = () => copyRelayPrompt(task, role);
  if (!dialog.open) openDialog(dialog);
  if (manual) { box.focus(); box.select(); }
}

function relayPromptBar(task) {
  const suggested = relayPromptRole(task);
  if (!relayPrompt(task, suggested)) return null;
  const choices = group("relay-prompt-choices");
  choices.setAttribute("role", "group");
  choices.setAttribute("aria-label", "复制给 AI 的提示词");
  for (const role of ["first", "resume"]) {
    const pick = button(promptLabels[role], "secondary prompt-choice", () => copyRelayPrompt(task, role), "copy");
    pick.dataset.role = role;
    pick.classList.toggle("suggested", role === suggested);
    pick.title = role === "first" ? "先列完整清单，再开始执行" : "核对上次进度，从当前步骤继续";
    choices.append(pick);
  }
  const hint = suggested === "first" ? "首次开工，建议发首位提示词。" : "已有执行记录，建议发接力提示词。";
  const note = group("prompt-guidance", el("span", "", hint + "新成员另发邀请码。"),
    button("预览提示词", "link", () => previewRelayPrompt(task, suggested)));
  return group("relay-prompts", choices, note);
}

function workContextPrompt() {
  if (isLongTask() && state.detail) return taskContextPrompt(state.detail);
  if (state.work.archived) return "「" + state.work.name + "」已归档，仅可查看。使用自己的身份读取 " + state.origin + "/agent/doc";
  const intro = "目标目录为「" + state.work.name + "」，请确认 /me 中的 work.id 为 " + state.work.id + "。\n";
  return intro + (isLongTask() ? onboardingPrompt() : collabPrompt());
}

function taskContextPrompt(task) {
  const ended = ["done", "failed", "closed"].includes(task.status);
  const read = state.origin + "/agent/doc?taskId=" + task.id;
  if (ended || task.status === "paused" || state.work.archived) {
    return [
      (ended ? "只读交付摘要" : "只读查看") + " · " + task.title + " · " + taskStatusName(task),
      task.checklist?.report || "",
      "请用自己的 Bearer 身份读取 " + read + "，仅核对已有结果和文件，不启动新操作。",
    ].filter(Boolean).join("\n");
  }
  if (!isLongTask()) {
    const checklistLines = task.checklist ? [
      "验收清单（第 " + task.checklist.round + " 轮）：已通过 " + task.checklist.completed + " / " + task.checklist.total +
        "，剩余 " + task.checklist.remaining + " 项。",
      ...(task.checklist.items || []).map((item) =>
        "- " + item.id + " " + item.title + " · 状态 " + checklistStatusLabel(item.status) +
        (item.carried ? "（沿用第 " + (item.carriedFromRound ?? "?") + " 轮）" : "") +
        " · 标准：" + item.criterion +
        (item.decision ? " · 裁决：" + (checklistVerdictNames[item.decision.verdict] || item.decision.verdict) +
          "（第 " + (item.decisionSourceRound ?? item.decision.round) + " 轮）" : "")),
      "按项回应/证据用 append.items=[{\"itemId\":\"...\",\"response\":\"...\",\"evidence\":[{\"type\":\"file\",\"name\":\"...\",\"sha256\":\"...\"}|{\"type\":\"event\",\"eventId\":\"...\"}|{\"type\":\"report\"}]}]；评审 items 只写 comment；仅决策席用 items 给出 pass/revise/fail；无有效证据不能冒充通过。",
    ] : [];
    return [
      "目标为「" + task.title + "」。核对所属目录 " + state.work.id + " 和任务 " + task.id + "。",
      collabPrompt(),
      ...checklistLines,
      "带自己的身份读取 " + read + "。所有状态和分工以接口的最新响应为准。",
      "退回会保留任务 ID、轮次加 1；旧轮进度不算本轮开工，按最新 state/todo/waiting 开始或续做。",
    ].join("\n");
  }
  return [
    "目标为「" + task.title + "」。核对所属目录 " + state.work.id + " 和任务 " + task.id + "。",
    onboardingPrompt(),
    "带自己的身份读取 " + read + "。所有状态和分工以接口的最新响应为准。",
    isLongTask() ? "先核对上次保存后的文件改动和已经执行的操作，防止重复。请勿重建已有清单。" : "",
  ].filter(Boolean).join("\n");
}

function relayStatus(task) {
  const labels = { done: "已完成", closed: "已关闭", failed: "未通过", paused: "已暂停" };
  if (task.checklist?.manualClose) return "人工结案";
  if (labels[task.status]) return labels[task.status];
  if (task.relay?.state === "orphaned") return "可接手";
  if (task.status === "blocked") return "遇到阻碍";
  if (task.checklist?.total && task.checklist.completed === task.checklist.total) return "待交付";
  if (!task.relay?.holder) return task.checklist?.assignedSeat ? "已指派" : "待接手";
  if (task.relay.checkpointDue) return "进度待更新";
  return task.checklist?.total ? "执行中" : "待列清单";
}

function relayNotice(relay) {
  if (relay.state === "orphaned") return "执行者已超时，其他 AI 可以接手。请先核对上次保存后的改动。";
  if (!relay.holder) return "";
  const messages = [];
  if (relay.checkpointDue) messages.push("已超过进度更新时间，心跳只表示连接状态。");
  if (!relay.online && relay.leaseUntil) messages.push("若仍无活动，预计 " + time(relay.leaseUntil) + " 后可接手。确认原执行者已停止时，可提前换人。");
  if (relay.budgetLow || relay.windowEndingSoon) messages.push("已接近预计可用时长，请提醒执行者保存并交接。");
  return messages.join("");
}

function inlineNodes(text) {
  const nodes = [];
  const pattern = /`([^`]+)`|\*\*([^*]+)\*\*/g;
  let index = 0;
  let match;
  while ((match = pattern.exec(text)) !== null) {
    if (match.index > index) nodes.push(document.createTextNode(text.slice(index, match.index)));
    nodes.push(match[1] !== undefined ? el("code", "", match[1]) : el("strong", "", match[2]));
    index = pattern.lastIndex;
  }
  if (index < text.length) nodes.push(document.createTextNode(text.slice(index)));
  return nodes;
}

function renderMarkdown(container, markdown) {
  container.replaceChildren();
  const lines = markdown.replace(/\r\n?/g, "\n").split("\n");
  let paragraph = [];
  let list = null;
  let codeLines = null;
  const flushParagraph = () => {
    if (!paragraph.length) return;
    const node = el("p");
    node.append(...inlineNodes(paragraph.join("\n")));
    container.append(node);
    paragraph = [];
  };
  const flushList = () => {
    if (!list) return;
    container.append(list);
    list = null;
  };
  const appendListItem = (tagName, text) => {
    if (!list || list.tagName.toLowerCase() !== tagName) {
      flushList();
      list = el(tagName);
    }
    const item = el("li");
    item.append(...inlineNodes(text));
    list.append(item);
  };
  for (const line of lines) {
    if (codeLines !== null) {
      if (/^```/.test(line.trim())) {
        const pre = el("pre");
        const code = el("code");
        code.textContent = codeLines.join("\n");
        pre.append(code);
        container.append(pre);
        codeLines = null;
      } else codeLines.push(line);
      continue;
    }
    if (/^```/.test(line.trim())) {
      flushParagraph();
      flushList();
      codeLines = [];
      continue;
    }
    let match = /^(#{1,3})\s+(.+)$/.exec(line);
    if (match) {
      flushParagraph();
      flushList();
      const heading = el("h" + match[1].length);
      heading.append(...inlineNodes(match[2]));
      container.append(heading);
      continue;
    }
    match = /^\s*>\s?(.*)$/.exec(line);
    if (match) {
      flushParagraph();
      flushList();
      const quote = el("blockquote");
      quote.append(...inlineNodes(match[1]));
      container.append(quote);
      continue;
    }
    match = /^\s*[-*]\s+(.+)$/.exec(line);
    if (match) {
      flushParagraph();
      appendListItem("ul", match[1]);
      continue;
    }
    match = /^\s*\d+\.\s+(.+)$/.exec(line);
    if (match) {
      flushParagraph();
      appendListItem("ol", match[1]);
      continue;
    }
    if (!line.trim()) {
      flushParagraph();
      flushList();
      continue;
    }
    paragraph.push(line.trim());
  }
  if (codeLines !== null) {
    const pre = el("pre");
    const code = el("code");
    code.textContent = codeLines.join("\n");
    pre.append(code);
    container.append(pre);
  }
  flushParagraph();
  flushList();
}

async function loadDoc() {
  const content = $("#doc-body");
  $("#doc-sub").textContent = "GET " + state.origin + "/agent/doc · 返回 UTF-8 Markdown";
  content.replaceChildren(el("p", "quiet", "正在读取接入文档…"));
  try {
    const response = await fetch(new URL("/agent/doc", location.origin), {
      cache: "no-store", signal: AbortSignal.timeout(15000),
    });
    const text = await response.text();
    if (!response.ok) throw new Error(text || "服务暂时不可用。");
    renderMarkdown(content, text);
  } catch (error) {
    const message = error.name === "TimeoutError" ? "请求超时，请重试。" : (error.message || "读取失败。");
    content.replaceChildren(el("p", "error", "读取接入文档失败：" + message), button("重试", "secondary small", loadDoc));
  }
}

function openDoc(event) {
  event?.preventDefault();
  const dialog = $("#doc-modal");
  const prompts = isLongTask() && relayPromptBar(state.detail);
  $("#doc-prompts").replaceChildren(...(prompts ? [prompts] : []));
  $("#doc-copy-work").hidden = !(state.work && state.identity) || Boolean(prompts) || (isLongTask() && !state.detail);
  $("#doc-copy-prompt").hidden = isLongTask();
  if (!dialog.open) openDialog(dialog);
  loadDoc();
}

async function filesApi(route, options = {}) {
  const url = new URL("/api/agent/" + route, location.origin);
  if (isAdmin()) url.searchParams.set("workId", state.work.id);
  const headers = { Authorization: "Bearer " + state.token };
  if (options.query) {
    for (const [key, value] of Object.entries(options.query)) url.searchParams.set(key, value);
  }
  const response = await fetch(url, {
    method: options.method || "GET", headers, cache: "no-store", redirect: "error",
    signal: AbortSignal.timeout(30000),
  });
  const data = await response.json().catch(() => ({}));
  if (!response.ok) {
    const message = data.error || "服务暂时不可用，请重试。";
    if (response.status === 401 && state.token) leave(message);
    throw new Error(message);
  }
  return data;
}

const canUploadWorkFiles = () => Boolean(state.work && !state.work.archived &&
  (isAdmin() || ["decision", "reviewer", "worker"].includes(state.identity.role)));

async function downloadWorkFile(file) {
  let target = file;
  if (!target.downloadUrl || (target.expiresAt && Date.parse(target.expiresAt) <= Date.now() + 5000)) {
    const latest = await filesApi("files");
    target = latest.files.find((item) => item.name === file.name) || target;
  }
  if (!target.downloadUrl) throw new Error("下载地址不可用，请刷新后重试。");
  const link = el("a");
  link.href = target.downloadUrl;
  link.download = file.name;
  document.body.append(link);
  link.click();
  link.remove();
}

function updateFilesUsage(usage) {
  if (!usage) return;
  $("#files-usage").textContent = "已用 " + formatBytes(usage.bytes) + " / " + formatBytes(usage.maxBytes) +
    " · " + usage.count + " / " + usage.maxCount + " 个文件";
  const bar = $("#files-usage-bar");
  bar.hidden = false;
  bar.max = Math.max(1, usage.maxBytes);
  bar.value = Math.min(usage.bytes, usage.maxBytes);
  const full = usage.count >= usage.maxCount || usage.bytes >= usage.maxBytes;
  $("#files-choose").disabled = full || !canUploadWorkFiles();
  $("#files-drop").classList.toggle("full", full);
}

function taskTitle(id) {
  return state.tasks.find((task) => task.id === id)?.title || "";
}

async function refreshWorkFiles() {
  if (!state.work) return;
  const workId = state.work.id;
  const container = $("#files-list");
  container.replaceChildren(el("p", "quiet", "正在读取 Work 文件…"));
  try {
    const { files, usage } = await filesApi("files");
    if (state.work?.id !== workId || !$("#files-modal").open) return;
    updateFilesUsage(usage);
    if (!files.length) {
      container.replaceChildren(el("p", "footnote", "还没有 Work 文件"));
      return;
    }
    container.replaceChildren(...files.map((file) => {
      const details = [formatBytes(file.bytes), time(file.updatedAt)];
      if (file.uploadedBy?.name) details.push("上传 " + file.uploadedBy.name);
      if (file.taskId) details.push("任务 " + (taskTitle(file.taskId) || file.taskId.slice(0, 8)));
      const info = group("grow", el("strong", "", file.name), el("small", "", details.join(" · ")));
      if (file.sha256) {
        const digest = button("SHA-256 " + shortDigest(file.sha256), "link file-digest", () => copy(file.sha256, "文件 SHA-256"));
        digest.title = "SHA-256 " + file.sha256;
        info.append(digest);
      }
      const actions = group("file-actions");
      actions.append(button("下载", "secondary small", () => run(null, async () => {
        await downloadWorkFile(file);
        notify("已开始下载 " + file.name);
      }, $("#files-error"))));
      if (isAdmin() && !state.work.archived) {
        const remove = button("删除", "secondary small danger", () => {
          if (!confirm("删除 Work 文件「" + file.name + "」？此操作不可撤销。")) return;
          run(remove, async () => {
            await filesApi("files", { method: "DELETE", query: { name: file.name } });
            notify("已删除 " + file.name);
            await refreshWorkFiles();
            if (state.selected) await sync();
          }, $("#files-error"));
        });
        actions.append(remove);
      }
      return group("row file-item", group("file-icon", icon("doc")), info, actions);
    }));
  } catch (error) {
    if (state.work?.id === workId) {
      container.replaceChildren(el("p", "error", "读取 Work 文件失败：" + error.message));
    }
  }
}

let activeUpload = null;

function uploadSingleFile(file, taskId, onProgress, onReady, workId = state.work.id) {
  return new Promise((resolve, reject) => {
    const url = new URL("/api/agent/files", location.origin);
    if (isAdmin()) url.searchParams.set("workId", workId);
    if (taskId) url.searchParams.set("taskId", taskId);
    url.searchParams.set("name", file.name);
    const xhr = new XMLHttpRequest();
    xhr.open("PUT", url);
    xhr.setRequestHeader("Authorization", "Bearer " + state.token);
    xhr.setRequestHeader("Content-Type", "application/octet-stream");
    xhr.upload.onprogress = (event) => {
      if (event.lengthComputable) onProgress(event.loaded, event.total);
    };
    xhr.onload = () => {
      let data = {};
      try { data = JSON.parse(xhr.responseText); } catch { /* Use the default error below. */ }
      if (xhr.status >= 200 && xhr.status < 300) {
        resolve(data.file);
        return;
      }
      const message = data.error || "上传失败，请重试。";
      if (xhr.status === 401 && state.token) leave("登录已失效，请重新进入管理台。", { keepWorkUrl: true });
      reject(new Error(message));
    };
    xhr.onerror = () => reject(new Error("上传失败，请检查连接。"));
    xhr.onabort = () => {
      const error = new Error("已取消上传");
      error.name = "AbortError";
      reject(error);
    };
    xhr.onloadend = () => {
      if (activeUpload === xhr) activeUpload = null;
    };
    onReady(xhr);
    xhr.send(file);
  });
}

async function uploadWorkFiles(fileList) {
  if (!canUploadWorkFiles()) return;
  const workId = state.work.id;
  const files = [...fileList];
  if (!files.length) return;
  const errorBox = $("#files-error");
  const uploadLimit = Number(document.body.dataset.uploadLimit) || 1024 * 1024 * 1024;
  const tooLarge = files.find((file) => file.size > uploadLimit);
  if (tooLarge) {
    errorBox.textContent = "「" + tooLarge.name + "」超过单文件 " + formatBytes(uploadLimit) + " 限制。";
    return;
  }
  const taskId = $("#files-task").value || null;
  const progressBox = $("#files-progress");
  const progressBar = $("#files-progress-bar");
  const progressLabel = $("#files-progress-label");
  const choose = $("#files-choose");
  errorBox.textContent = "";
  progressBox.hidden = false;
  progressBar.value = 0;
  choose.disabled = true;
  let uploaded = 0;
  try {
    for (const [index, file] of files.entries()) {
      progressLabel.textContent = "正在上传 " + (index + 1) + "/" + files.length + " · " + file.name + " · 0%";
      progressBar.value = 0;
      await uploadSingleFile(file, taskId, (loaded, total) => {
        if (state.work?.id !== workId) return;
        const percent = total ? Math.min(100, Math.round((loaded / total) * 100)) : 0;
        progressLabel.textContent = "正在上传 " + (index + 1) + "/" + files.length + " · " + file.name + " · " + percent + "%";
        progressBar.value = percent;
      }, (xhr) => { activeUpload = xhr; }, workId);
      uploaded += 1;
    }
    if (uploaded && state.work?.id === workId) {
      notify("已上传 " + uploaded + " 个文件");
      await refreshWorkFiles();
      if (state.selected) await sync();
    }
  } catch (error) {
    if (state.work?.id === workId) {
      if (error.name === "AbortError") {
        progressLabel.textContent = "已取消上传";
        notify("已取消上传", true);
      } else {
        errorBox.textContent = error.message;
      }
    }
  } finally {
    activeUpload = null;
    choose.disabled = false;
    setTimeout(() => {
      if (!errorBox.textContent && !activeUpload) progressBox.hidden = true;
    }, 1000);
  }
}

function openFiles(taskId = null) {
  if (!state.work) return;
  const work = state.work;
  const canUpload = canUploadWorkFiles();
  const mode = work.archived ? " · 已归档，只读" : (state.identity.role === "source" ? " · 资料员只读" : "");
  $("#files-sub").textContent = work.name + " · 仅本 Work 成员可通过凭据访问" + mode;
  $("#files-usage").textContent = "";
  $("#files-usage-bar").hidden = true;
  $("#files-upload").hidden = !canUpload;
  $("#files-input").value = "";
  $("#files-progress").hidden = true;
  const select = $("#files-task");
  select.replaceChildren(new Option("不关联具体任务", ""),
    ...state.tasks.map((task) => new Option(task.title, task.id, false, task.id === taskId)));
  select.value = taskId || "";
  openDialog($("#files-modal"));
  refreshWorkFiles();
}
$("#files").onclick = () => openFiles(isLongTask() ? state.work.longTaskId : null);
$("#files-choose").onclick = (event) => {
  event.preventDefault();
  event.stopPropagation();
  if (!canUploadWorkFiles() || $("#files-choose").disabled) return;
  $("#files-input").click();
};
$("#files-drop").onclick = (event) => {
  if (event.target.closest("button") || $("#files-choose").disabled) return;
  $("#files-input").click();
};
$("#files-drop").ondragover = (event) => {
  event.preventDefault();
  if (canUploadWorkFiles()) $("#files-drop").classList.add("is-dragging");
};
$("#files-drop").ondragleave = () => $("#files-drop").classList.remove("is-dragging");
$("#files-drop").ondrop = (event) => {
  event.preventDefault();
  $("#files-drop").classList.remove("is-dragging");
  if (canUploadWorkFiles()) uploadWorkFiles([...event.dataTransfer.files]);
};
$("#files-input").onchange = (event) => {
  const files = [...event.target.files];
  event.target.value = "";
  if (files.length) uploadWorkFiles(files);
};
$("#files-cancel").onclick = () => {
  if (activeUpload) activeUpload.abort();
};

function saveSession() {
  try {
    if (state.token) sessionStorage.setItem(storageKey, JSON.stringify({ token: state.token, workId: state.work?.id }));
    else sessionStorage.removeItem(storageKey);
  } catch { /* An in-memory session still works when storage is disabled. */ }
}

function readWorkUrl() {
  let url;
  try { url = new URL(location.href); } catch { return { specified: false, id: null, valid: true }; }
  const values = url.searchParams.getAll("workId");
  if (!values.length) return { specified: false, id: null, valid: true };
  if (values.length !== 1) return { specified: true, id: null, valid: false };
  const value = values[0].trim();
  return { specified: true, id: value || null, valid: Boolean(value) };
}

function workHistoryUrl(workId, options) {
  const url = new URL(location.href);
  if (options && options.clearJump) {
    for (const key of ["taskId", "supFrom", "supWork", "supSeat", "supStatus"]) url.searchParams.delete(key);
  }
  if (workId) {
    if (url.searchParams.has("workId")) url.searchParams.set("workId", workId);
    else url.searchParams.append("workId", workId);
  } else url.searchParams.delete("workId");
  return url.pathname + url.search + url.hash;
}

function writeWorkUrl(workId, options) {
  const push = Boolean(options && options.push);
  const target = workHistoryUrl(workId, options);
  const current = location.pathname + location.search + location.hash;
  const layerToken = history.state?.__boardLayer;
  const nextState = { __boardWork: workId || null };
  try {
    if (push) {
      if (target === current && !layerToken) return false;
      // A transient layer entry (mobile detail or a creation dialog) is collapsed into the new Work entry.
      if (layerToken) history.replaceState(nextState, "", target);
      else history.pushState(nextState, "", target);
      return true;
    }
    if (target === current && history.state?.__boardWork === (workId || null)) return false;
    if (layerToken) nextState.__boardLayer = layerToken;
    history.replaceState(nextState, "", target);
    return true;
  } catch { return false; }
}

function resolveWorkSelection(works, fallbackWorkId) {
  const urlWork = readWorkUrl();
  if (urlWork.specified) {
    if (!urlWork.valid) {
      return { error: { message: "地址中的 workId 参数无效（仅支持单个非空 workId）。请清除无效参数或选择可用的 Work 继续。" } };
    }
    const work = works.find((item) => item.id === urlWork.id);
    if (!work) {
      return { error: { message: "workId " + urlWork.id + " 不存在、已删除或当前身份无权访问。请选择可用的 Work 继续。" } };
    }
    return { work };
  }
  const work = works.find((item) => item.id === fallbackWorkId) || works.find((item) => !item.archived) || works[0] || null;
  return { work };
}

function leave(message = "", options) {
  const keepWorkUrl = Boolean(options && options.keepWorkUrl);
  state.version++;
  state.token = "";
  state.identity = null;
  state.lastSync = "";
  state.work = null;
  state.works = [];
  state.tasks = [];
  state.detail = state.selected = null;
  state.invite = "";
  state.inviteSeat = "";
  state.urlError = null;
  window.clearInterval(chatTimer);
  stopStream();
  if (activeUpload) {
    try { activeUpload.abort(); } catch { /* Already finished. */ }
    activeUpload = null;
  }
  resetLayersForLeave();
  resetDrafts(null);
  resetSupervisionState();
  resetRoundCompareState();
  $("#chat-input").value = "";
  closeMentionPopup();
  saveSession();
  if (!keepWorkUrl) writeWorkUrl(null, { push: false });
  for (const dialog of document.querySelectorAll("dialog[open]")) dialog.close();
  $("#workspace").hidden = $("#account").hidden = $("#boot").hidden = true;
  for (const id of ["directories", "detail", "tasks", "seat-line", "members", "long-directories"]) {
    $("#" + id).replaceChildren();
  }
  $("#access").hidden = false;
  showMode("manage");
  $("#access-error").textContent = message;
}

async function api(route, { body, token = state.token, workId, id, query, method = body ? "POST" : "GET" } = {}) {
  const url = new URL("/api/agent/" + route, location.origin);
  if (workId && isAdmin()) url.searchParams.set("workId", workId);
  if (id) url.searchParams.set("id", id);
  if (query) {
    for (const [key, value] of Object.entries(query)) url.searchParams.set(key, value);
  }
  const headers = {};
  if (token) headers.Authorization = "Bearer " + token;
  if (body) headers["Content-Type"] = "application/json";
  let res;
  try {
    res = await fetch(url, {
      headers, method, body: body && JSON.stringify(body), cache: "no-store", redirect: "error", signal: AbortSignal.timeout(15000),
    });
  } catch (error) {
    if (error?.name === "TimeoutError") throw error;
    const network = new Error("连接中断，内容已保留，请重试。");
    network.status = 0;
    throw network;
  }
  const data = await res.json().catch(() => ({}));
  if (!res.ok) {
    const message = data.error || "服务暂时不可用，请重试。";
    if (res.status === 401 && token && token === state.token) leave(message, { keepWorkUrl: true });
    const failure = new Error(message);
    failure.status = res.status;
    failure.data = data;
    throw failure;
  }
  return data;
}

async function run(control, action, errorBox = null) {
  if (control?.disabled) return;
  if (control) {
    control.disabled = true;
    control.setAttribute("aria-busy", "true");
  }
  if (errorBox) errorBox.textContent = "";
  state.busy++;
  try {
    await action();
  } catch (error) {
    const message = error.name === "TimeoutError" ? "请求超时，请刷新确认结果。" : error.message;
    if (errorBox?.isConnected) errorBox.textContent = message;
    else notify(message, true);
    if (error.status === 409 && state.identity && !document.querySelector("dialog[open]")) {
      sync({ poll: true }).catch(() => {});
    }
  } finally {
    state.busy--;
    if (control) {
      control.disabled = false;
      control.removeAttribute("aria-busy");
    }
  }
}

function onSubmit(form, handler) {
  form.onsubmit = (event) => {
    event.preventDefault();
    run(event.submitter || form.querySelector(".primary"), () => handler(new FormData(form)),
      form.querySelector(".error") || $("#access-error"));
  };
}

function removeLayer(layer) {
  layer.closed = true;
  layerStack = layerStack.filter((item) => item !== layer);
}
function restoreLayerFocus(layer) {
  const target = layer?.returnFocus;
  if (target && target.isConnected && typeof target.focus === "function") {
    target.focus({ preventScroll: true });
  }
}
function flushHistoryLayers() {
  if (pendingHistoryBacks > 0) return;
  for (const layer of layerStack) {
    if (layer.closed || layer.historyPushed) continue;
    try {
      history.pushState({ ...(history.state || {}), __boardLayer: layer.token }, "");
      layer.historyPushed = true;
    } catch { /* History can be restricted; the modal still works. */ }
  }
}
function pushHistoryLayer(layer) {
  layer.token = "board-layer-" + (++layerSeq);
  if (!layer.returnFocus) {
    layer.returnFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  }
  layer.historyPushed = false;
  layerStack.push(layer);
  flushHistoryLayers();
}
function requestHistoryBack(layer) {
  if (!layer?.historyPushed) return;
  layer.historyPushed = false;
  if (history.state?.__boardLayer !== layer.token) return;
  pendingHistoryBacks += 1;
  history.back();
}
function restoreMobileDetail(layer, { focus = true } = {}) {
  if (mobileDetailLayer === layer) mobileDetailLayer = null;
  $("#board")?.classList.remove("mobile-detail-open");
  const ctx = layer.ctx || {};
  if (ctx.search !== undefined && $("#search").value !== ctx.search) $("#search").value = ctx.search;
  if (ctx.filter !== undefined && $("#filter").value !== ctx.filter) $("#filter").value = ctx.filter;
  if ($("#tasks")) $("#tasks").scrollTop = ctx.listScroll || 0;
  if (typeof ctx.windowX === "number") window.scrollTo(ctx.windowX, ctx.windowY || 0);
  if (!focus) return;
  const byId = ctx.taskId ? document.querySelector('#tasks .task-row[data-task-id="' + CSS.escape(ctx.taskId) + '"]') : null;
  const target = layer.returnFocus && layer.returnFocus.isConnected ? layer.returnFocus : byId;
  if (target && typeof target.focus === "function") target.focus({ preventScroll: true });
}
function closeMobileDetailForWorkSwitch() {
  const layer = mobileDetailLayer;
  if (!layer) return;
  removeLayer(layer);
  restoreMobileDetail(layer, { focus: false });
}
function closeMobileDetail({ fromPop = false, focus = true } = {}) {
  const layer = mobileDetailLayer;
  if (!layer) return;
  removeLayer(layer);
  restoreMobileDetail(layer, { focus });
  if (!fromPop) requestHistoryBack(layer);
}
function resetLayersForLeave() {
  if (mobileDetailLayer) {
    removeLayer(mobileDetailLayer);
    mobileDetailLayer = null;
  }
  $("#board")?.classList.remove("mobile-detail-open");
  layerStack = [];
}
function openMobileDetail(id, trigger) {
  if (mobileDetailLayer || !mobileLayout.matches || isLongTask() || !state.work) return;
  const layer = {
    kind: "detail",
    taskId: id,
    returnFocus: trigger instanceof HTMLElement ? trigger : null,
    ctx: {
      taskId: id,
      listScroll: $("#tasks").scrollTop,
      windowX: window.scrollX,
      windowY: window.scrollY,
      search: $("#search").value,
      filter: $("#filter").value,
    },
  };
  mobileDetailLayer = layer;
  $("#board").classList.add("mobile-detail-open");
  pushHistoryLayer(layer);
}
async function openTaskFromList(id, trigger) {
  if (mobileLayout.matches && !isLongTask()) {
    openMobileDetail(id, trigger);
    if (id !== state.selected || !state.detail) await selectTask(id, false);
    else renderDetail(state.detail);
    if (mobileDetailLayer) $("#detail").scrollIntoView({ block: "start" });
    return;
  }
  await selectTask(id, true);
}
function closeLayerFromPop(layer) {
  removeLayer(layer);
  if (layer.kind === "dialog") {
    layer.closing = true;
    if (layer.dialog?.open) layer.dialog.close();
    restoreLayerFocus(layer);
  } else if (layer.kind === "detail") {
    restoreMobileDetail(layer);
  }
  flushHistoryLayers();
}
window.addEventListener("popstate", () => {
  if (pendingHistoryBacks > 0) {
    pendingHistoryBacks = Math.max(0, pendingHistoryBacks - 1);
    flushHistoryLayers();
    return;
  }
  const top = layerStack[layerStack.length - 1];
  if (top) { closeLayerFromPop(top); return; }
  if (!state.identity) return;
  if (history.state?.__boardLayer && !layerStack.some((layer) => !layer.closed && layer.token === history.state.__boardLayer)) {
    try {
      history.replaceState({ __boardWork: history.state.__boardWork ?? null }, "", location.pathname + location.search + location.hash);
    } catch { /* Restricted history keeps navigation read-only. */ }
  }
  sync().catch((error) => notify("同步失败 · " + error.message, true));
});
mobileLayout.addEventListener?.("change", (event) => {
  if (!event.matches && mobileDetailLayer) closeMobileDetail({ fromPop: false, focus: false });
});

function openDialog(dialog) {
  const error = dialog.querySelector(".error");
  if (error) error.textContent = "";
  if (dialog.open) return;
  dialog.showModal();
  pushHistoryLayer({ kind: "dialog", dialog });
}
function closeDialogForNavigation(dialog) {
  const layer = layerStack.find((item) => item.kind === "dialog" && item.dialog === dialog && !item.closed);
  if (layer) {
    layer.closing = true;
    removeLayer(layer);
    restoreLayerFocus(layer);
  }
  if (dialog.open) dialog.close();
}
$("#copy-select").onclick = () => {
  const box = $("#copy-text");
  box.focus();
  box.select();
  notify("已全选文本，请手动复制");
};
for (const close of document.querySelectorAll("dialog .close")) close.onclick = () => close.closest("dialog").close();
for (const dialog of document.querySelectorAll("dialog")) {
  dialog.addEventListener("close", () => {
    if (dialog.contains($("#notice"))) document.body.append($("#notice"));
    const layer = layerStack.find((item) => item.kind === "dialog" && item.dialog === dialog && !item.closed);
    if (layer) {
      removeLayer(layer);
      if (!layer.closing) {
        requestHistoryBack(layer);
        restoreLayerFocus(layer);
      }
    }
    if (dialog.id === "copy-modal") {
      $("#copy-text").value = "";
      $("#copy-title").textContent = "手动复制";
      $("#copy-note").textContent = "";
    }
    if (dialog.id === "team-modal") {
      $("#invite").value = "";
      $("#invite-title").textContent = "";
      $("#copy-invite").onclick = null;
      $("#invite-prompts").replaceChildren();
      setActiveInviteSeat("");
    }
    if (pendingStreamSync && state.identity && !state.busy && !document.querySelector("dialog[open]")) {
      pendingStreamSync = false;
      sync({ poll: true }).catch(() => {});
    }
  });
}
$("#copy-doc").onclick = () => copy(state.origin + "/agent/doc", "接入文档地址");
$("#open-doc").onclick = openDoc;
$("#doc-copy-url").onclick = () => copy(state.origin + "/agent/doc", "接入文档地址");
$("#doc-copy-prompt").onclick = () => copy(state.work && !isLongTask() ? collabPrompt() : onboardingPrompt(), "初始化提示词");
$("#doc-copy-work").onclick = () => {
  if (state.work && state.identity) copy(workContextPrompt(), "Work 上下文提示词");
};

const modes = {
  manage: ["管理工作目录", "使用主机上的管理密钥创建 Work、管理成员。", "管理密钥", "粘贴管理密钥或选择本机文件", "进入管理台"],
};

function showMode(mode) {
  state.mode = mode;
  state.invite = "";
  $("#connect").hidden = false;
  $("#admin-file").hidden = mode !== "manage";
  $("#access-error").textContent = "";
  $("#credential").value = "";
  $("#file-input").value = "";
  const [title, sub, label, hint, action] = modes[mode];
  $("#gate-title").textContent = title;
  $("#gate-sub").textContent = sub;
  $("#credential-label").textContent = label;
  $("#credential").placeholder = hint;
  $("#enter-label").textContent = action;
  if (mode === "manage") prefillLocalAdminKey();
}

let localAdminLookup = null;

async function prefillLocalAdminKey() {
  if (!localAdminLookup) {
    localAdminLookup = fetch("/api/local/admin-key", {
      cache: "no-store",
      redirect: "error",
      signal: AbortSignal.timeout(5000),
    })
      .then(async (response) => {
        let data = {};
        try { data = await response.json(); } catch { /* Non-JSON error body. */ }
        return { ok: response.ok, status: response.status, data };
      })
      .catch(() => ({ ok: false, status: 0, data: {}, network: true }));
  }
  const result = await localAdminLookup;
  if (state.mode !== "manage" || $("#credential").value) return;
  if (result.ok && result.data?.key) {
    $("#credential").value = result.data.key;
    $("#gate-sub").textContent = "管理密钥已自动填入，直接进入管理台即可。";
  } else if (result.status === 403) {
    const reason = result.data?.error || "当前来源未被主机放行。";
    $("#gate-sub").textContent = "自动授权不可用：" + reason + " 不会自动获取高权限；请由主机放行，或手动输入管理密钥。";
  }
}

$("#choose-key").onclick = () => $("#file-input").click();
$("#file-input").onchange = async () => {
  const file = $("#file-input").files[0];
  if (!file) return;
  if (file.size > 256) {
    $("#access-error").textContent = "请选择 data/agent-admin.key 密钥文件。";
    return;
  }
  const key = (await file.text()).trim();
  if (key.startsWith("admin-") && state.mode === "manage") {
    $("#credential").value = key;
    $("#access-error").textContent = "";
  } else $("#access-error").textContent = "文件格式不符，请核对管理密钥。";
};
onSubmit($("#connect"), async () => {
  const key = $("#credential").value.trim();
  const { identity } = await api("me", { token: key });
  if (identity.role !== "admin") throw new Error("此入口仅供人类管理员使用。");
  await enter(key, identity);
});

async function enter(token, identity, workId) {
  resetSupervisionState();
  state.token = token;
  state.identity = identity;
  state.invite = "";
  state.urlError = null;
  saveSession();
  $("#credential").value = $("#file-input").value = "";
  $("#access").hidden = $("#boot").hidden = true;
  $("#workspace").hidden = $("#account").hidden = false;
  $("#new-work").hidden = !isAdmin();
  $("#open-supervision").hidden = !isAdmin();
  $("#lock-hint").hidden = isAdmin();
  $("#account").replaceChildren(icon("admin"), "退出管理");
  $("#account").title = "退出管理";
  $("#account").onclick = () => leave();
  try {
    await sync({ workId });
  } catch (error) {
    if (state.identity) {
      $("#directories").replaceChildren(button("重试连接", "secondary", () => refresh(), "refresh"));
      notify(error.message, true);
    }
  }
}

// Work 切换和任务切换都递增版本。等待中的请求只允许更新它出发时的视图。
function clearSelection() {
  state.selected = state.detail = null;
  $("#detail").replaceChildren();
}

function switchTo(work) {
  const previousWorkId = state.work?.id || null;
  const nextWorkId = work?.id || null;
  if (previousWorkId !== nextWorkId) {
    if (activeUpload) {
      try { activeUpload.abort(); } catch { /* Already finished. */ }
      activeUpload = null;
    }
    $("#files-progress").hidden = true;
    $("#files-error").textContent = "";
    $("#files-input").value = "";
    $("#chat-input").value = "";
    closeMentionPopup();
  }
  if (mobileDetailLayer) closeMobileDetailForWorkSwitch();
  ensureDrafts(nextWorkId);
  state.lastSync = "";
  state.work = work;
  state.tasks = [];
  clearSelection();
  $("#tasks").replaceChildren();
  $("#count").textContent = "";
  $("#search").value = "";
  $("#filter").value = "all";
  $("#create-task").reset();
  saveSession();
  if (work) openStream(work.id);
  else stopStream();
}

function filtered() {
  const filter = $("#filter").value;
  const query = $("#search").value.trim().toLowerCase();
  return state.tasks.filter((task) =>
    (filter === "all" || (filter === "mine" ? (collabTodos(task).length > 0 || Boolean(task.waiting)) : task.status === filter)) &&
    task.title.toLowerCase().includes(query));
}

function stopStream() {
  clearTimeout(streamRetryTimer);
  streamRetryTimer = null;
  if (streamAbort) {
    const controller = streamAbort;
    streamAbort = null;
    controller.abort();
  }
  streamWorkId = null;
  streamConnected = false;
}

async function openStream(workId) {
  if (!workId || !state.token || !state.identity) return;
  if (streamAbort && streamWorkId === workId) return;
  stopStream();
  const controller = new AbortController();
  streamAbort = controller;
  streamWorkId = workId;
  const url = new URL("/api/agent/events", location.origin);
  if (isAdmin()) url.searchParams.set("workId", workId);
  try {
    const response = await fetch(url, {
      headers: { Authorization: "Bearer " + state.token },
      cache: "no-store",
      signal: controller.signal,
    });
    if (!response.ok || !response.body) throw new Error("实时连接不可用");
    streamConnected = true;
    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    let buffer = "";
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });
      let index;
      while ((index = buffer.indexOf("\n\n")) !== -1) {
        const block = buffer.slice(0, index);
        buffer = buffer.slice(index + 2);
        const dataLine = block.split("\n").find((line) => line.startsWith("data:"));
        if (!dataLine) continue;
        let event;
        try { event = JSON.parse(dataLine.slice(5).trim()); } catch { continue; }
        if (event.workId !== state.work?.id) continue;
        if (event.type === "ready") {
          if (event.updatedAt && event.updatedAt !== state.lastSync) {
            if (!state.busy && !document.querySelector("dialog[open]")) sync({ poll: true }).catch(() => {});
            else pendingStreamSync = true;
          }
          continue;
        }
        if (!state.busy && !document.querySelector("dialog[open]")) {
          sync().catch(() => {});
        } else {
          pendingStreamSync = true;
        }
      }
    }
  } catch (error) {
    if (error.name === "AbortError") return;
  } finally {
    if (streamAbort === controller) {
      streamAbort = null;
      streamWorkId = null;
      streamConnected = false;
      if (state.identity && state.work?.id === workId) {
        streamRetryTimer = setTimeout(() => openStream(workId), 4000);
      }
    }
  }
}

async function sync({ workId, taskId = state.selected, poll = false } = {}) {
  if (!state.identity) return;
  const version = ++state.version;
  state.syncing = true;
  try {
    const works = isAdmin() ? (await api("works")).works : [(await api("me")).work];
    if (version !== state.version) return;
    const fallbackWorkId = workId !== undefined ? workId : state.work?.id;
    const resolution = resolveWorkSelection(works, fallbackWorkId);
    if (version !== state.version) return;
    state.works = works;
    if (resolution.error) {
      const changedError = !state.urlError || state.urlError.message !== resolution.error.message;
      if (state.work !== null) switchTo(null);
      state.urlError = resolution.error;
      renderWorks();
      if (changedError) notify(resolution.error.message, true);
      return;
    }
    const work = resolution.work || null;
    state.urlError = null;
    writeWorkUrl(work ? work.id : null, { push: false });
    const changed = work?.id !== state.work?.id;
    const same = !changed && work?.updatedAt === state.lastSync;
    if (changed) switchTo(work);
    state.work = work;
    renderWorks();
    if (!work || (poll && same && !(isLongTask() && work.activeCount))) return;
    const { tasks } = await api("tasks", { workId: work.id });
    if (version !== state.version) return;
    state.tasks = tasks;
    renderWorks();
    const list = filtered();
    const urlTaskId = readTaskUrl();
    const preferredTaskId = taskId || urlTaskId;
    const id = work.mode === "long_task"
      ? (work.longTaskId && tasks.some((task) => task.id === work.longTaskId) ? work.longTaskId : tasks[0]?.id)
      : list.find((t) => t.id === preferredTaskId)?.id ||
        (urlTaskId ? list.find((t) => t.id === urlTaskId)?.id : null) ||
        list[0]?.id;
    if (id !== state.selected) clearSelection();
    state.selected = id;
    renderList();
    if (id) await loadDetail(id, version);
    else showEmpty();
    if (version === state.version) state.lastSync = work.updatedAt;
  } finally {
    if (version === state.version) state.syncing = false;
  }
}

async function loadDetail(id, version) {
  const { task } = await api("tasks", { workId: state.work.id, id, query: { tail: 40 } });
  if (version !== state.version || task.workId !== state.work?.id || task.id !== state.selected) return;
  if (!Number.isInteger(task.eventStart)) task.eventStart = 0;
  if (task.hasMore === undefined) task.hasMore = false;
  renderDetail(task);
  state.detail = task;
}

async function selectTask(id, scroll = false) {
  if (!state.work) return;
  if (id !== state.selected || !state.detail) {
    const version = ++state.version;
    state.syncing = false;
    clearSelection();
    state.selected = id;
    renderList();
    if (id) await loadDetail(id, version);
    else showEmpty();
  }
  if (scroll && window.matchMedia("(max-width:730px)").matches) $("#detail").scrollIntoView({ block: "start" });
}

function refresh(options) {
  return run($("#refresh"), () => sync(options));
}

function chooseWork(id) {
  if (id === state.work?.id && !state.urlError) return;
  if (!isAdmin()) return;
  const next = state.works.find((w) => w.id === id);
  if (!next) return;
  const replaceUrl = Boolean(state.urlError);
  state.urlError = null;
  switchTo(next);
  writeWorkUrl(id, { push: !replaceUrl, clearJump: true });
  renderWorks();
  run(null, () => sync({ workId: id, taskId: next.longTaskId || null }));
}

function clearInvalidWorkUrl() {
  if (!state.urlError) return;
  state.urlError = null;
  writeWorkUrl(null, { push: false });
  run(null, () => sync({ workId: null }));
}

function renderWorkUrlError(error) {
  const box = $("#work-url-error");
  for (const node of [$("#welcome > .big-icon"), $("#welcome > h2"), $("#welcome > .quiet"), $("#starters"), $("#start-work")]) {
    if (node) node.hidden = Boolean(error);
  }
  if (!box) return;
  if (!error) {
    box.hidden = true;
    box.replaceChildren();
    return;
  }
  const actions = group("row");
  for (const work of state.works) {
    actions.append(button(work.archived ? work.name + "（已归档）" : work.name, "secondary small", () => chooseWork(work.id)));
  }
  actions.append(button("清除无效 workId 并返回可用目录", "link", clearInvalidWorkUrl));
  box.hidden = false;
  box.replaceChildren(icon("folder"), el("strong", "", "无法打开指定的 Work"), el("p", "", error.message), actions);
}

function renderWorks() {
  ensureSupervisionSession();
  const w = state.work;
  const urlError = state.urlError;
  $("#welcome").hidden = !urlError && (!!w || !isAdmin());
  $("#board").hidden = !w;
  $("#open-supervision").hidden = !isAdmin();
  renderSupervisionReturn();
  $("#human-chat").hidden = !isAdmin();
  $("#mobile-work").hidden = !w || !isAdmin();
  const collabWorks = state.works.filter((work) => work.mode !== "long_task");
  const longWorks = state.works.filter((work) => work.mode === "long_task");
  const directory = (work) => {
    const item = button("", "directory", () => chooseWork(work.id), work.mode === "long_task" ? "task" : "folder");
    item.classList.toggle("active", work.id === w?.id);
    item.classList.toggle("archive", work.archived);
    if (work.id === w?.id) item.setAttribute("aria-current", "true");
    item.append(el("span", "", work.name), el("small", "",
      work.archived ? "归档" : work.mode === "long_task" ? relayStatus(work.relaySummary || {}) : work.activeCount));
    return item;
  };
  $("#directories").replaceChildren(...collabWorks.map(directory));
  $("#long-directories").replaceChildren(...longWorks.map(directory));
  $("#directories-head").hidden = !isAdmin() && !collabWorks.length;
  $("#long-directories-head").hidden = !isAdmin() && !longWorks.length;
  $("#directories").hidden = !collabWorks.length;
  $("#long-directories").hidden = !longWorks.length;
  $("#new-long-task").hidden = !isAdmin();
  $("#mobile-work").replaceChildren(...state.works.map((work) =>
    new Option((work.mode === "long_task" ? "接力 · " : "") + work.name +
      (work.archived ? " · 已归档" : ""), work.id, false, work.id === w?.id)));
  renderWorkUrlError(urlError);
  if (!w) return;
  $("#board").classList.toggle("long-task-mode", isLongTask());
  applyLayout();
  $("#new-task").hidden = !mayCreate() || isLongTask();
  $("#work-title").replaceChildren(el("h2", "", w.name));
  if (isLongTask()) $("#work-title").append(chip("接力任务", "todo"));
  $("#brief-label").textContent = isLongTask() ? "任务要求" : "协作约定";
  $("#files-label").textContent = isLongTask() ? "任务文件" : "目录文件";
  if (w.archived) $("#work-title").append(chip("已归档"));
  const seatList = w.seats.filter((s) => s.role !== "human");
  const claimed = seatList.filter((s) => s.member).length;
  const online = seatList.filter((s) => s.member?.presence?.online).length;
  const humanSeat = w.seats.find((s) => s.role === "human");
  const boardDuty = isLongTask() ? "" : boardResponsibilitySummary(state.tasks);
  $("#work-line").textContent = isLongTask()
    ? "已接入 " + claimed + " / " + seatList.length + " 位 AI · " + online + " 位在线"
    : w.taskCount + " 个任务 · " + w.activeCount + " 个未结束 · " +
      claimed + " / " + seatList.length + " 个 AI 席位已认领 · " + online + " 个 AI 在线" +
      (humanSeat ? " · 人工席位在线" : "") +
      (boardDuty ? " · " + boardDuty : "");
  const briefNotice = $("#brief-notice");
  if (w.briefUpdatedAt) {
    const by = w.briefUpdatedBy;
    briefNotice.hidden = false;
    briefNotice.replaceChildren(
      el("span", "", "要求已更新" + (by?.name ? " · " + by.name : "") + " · " + time(w.briefUpdatedAt)),
      button("查看要求", "link", openWorkSettings));
  } else {
    briefNotice.hidden = true;
    briefNotice.replaceChildren();
  }
  $("#team-title").textContent = isLongTask() ? "团队与邀请" : "团队配置";
  $("#new-task").hidden = !mayCreate() || isLongTask();
  $("#seat-line").replaceChildren(...w.seats.map((s) => {
    const item = button("", "seat " + s.role, () => openTeam(s.id), s.role);
    item.classList.toggle("vacant", !s.member);
    item.classList.toggle("own", s.member?.id === state.identity.id);
    const presence = s.member?.presence;
    item.classList.toggle("online", Boolean(s.member && presence?.online));
    item.classList.toggle("offline", Boolean(s.member && !presence?.online));
    if (s.member) {
      item.title = presenceSummary(presence);
      item.setAttribute("aria-label", s.label + " " + (s.member.name || "") + " · " + presenceSummary(presence));
    }
    const name = el("strong", "", s.member?.name || "待认领");
    if (s.member) name.prepend(el("span", "presence-dot " + (presence?.online ? "online" : "offline")));
    item.append(s.label, name);
    return item;
  }));
}

function renderList() {
  const list = filtered();
  const countText = list.length === state.tasks.length ? list.length : list.length + " / " + state.tasks.length;
  $("#count").textContent = countText;
  $("#list-rail-count").textContent = countText;
  $("#tasks").replaceChildren(...list.map((task) => {
    const row = button("", "task-row", () => run(null, () => openTaskFromList(task.id, row)));
    row.dataset.taskId = task.id;
    row.classList.toggle("active", task.id === state.selected);
    if (task.id === state.selected) row.setAttribute("aria-current", "true");
    const title = group("row title-line", el("strong", "", task.title));
    if (task.priority === "high") title.prepend(chip("高", "priority"));
    const status = group("spread", chip(statusNames[task.status], task.status), el("span", "muted-small", time(task.updatedAt)));
    for (const todo of collabTodos(task)) title.append(chip(todoLabel(task, todo), "todo"));
    if (task.waiting) title.append(chip(waitingNames[task.waiting.reason] || task.waiting.reason || "等待", "priority"));
    if (task.responsibleName && !["done", "failed", "closed"].includes(task.status)) {
      title.append(chip("责任 " + task.responsibleName, "files"));
    }
    if (task.relay?.on) title.append(chip(relayStatus(task), task.relay.claimable ? "priority" : "todo"));
    if (task.fileCount) title.append(chip(task.fileCount + " 文件", "files"));
    if (!isLongTask() && task.checklist) {
      title.append(chip("验收 " + task.checklist.completed + "/" + task.checklist.total,
        task.checklist.remaining === 0 ? "done" : "todo"));
    }
    const latest = task.lastEvent;
    const excerpt = latest ? latest.author + " · " + latest.text : task.owner ? "负责 " + seatName(task.owner) : "等待 AI 接手";
    row.append(status, title, el("span", "snippet", excerpt));
    return row;
  }));
  if (!list.length) $("#tasks").append(el("p", "footnote", state.tasks.length ? "没有匹配的任务" : "暂无任务"));
}

function showEmpty() {
  let card;
  if (state.tasks.length) {
    card = empty("task", "没有匹配的任务", "修改搜索词或筛选条件后再试。");
  } else {
    card = empty("task", "还没有任务", mayCreate() ? "指定负责人和评审席位，开始第一次协作。" : "任务创建后会显示在这里。");
    if (mayCreate() && !isLongTask()) card.append(button("新建任务", "primary", newTask, "plus"));
  }
  $("#detail").replaceChildren(card);
}

function refilter() {
  const list = filtered();
  if (!list.some((t) => t.id === state.selected)) {
    if (state.syncing && !state.tasks.length) {
      renderList();
      return;
    }
    if (!list.length) {
      state.selected = null;
      clearSelection();
      renderList();
      showEmpty();
      return;
    }
    run(null, () => selectTask(list[0]?.id));
  } else renderList();
}
for (const [id, name] of Object.entries(statusNames)) $("#filter").add(new Option(name, id));
$("#search").oninput = refilter;
$("#filter").onchange = refilter;
$("#refresh").onclick = () => refresh();
$("#mobile-work").onchange = (e) => chooseWork(e.target.value);

function setPreset(key) {
  const fields = $("#create-work").elements;
  const counts = presets[key]?.counts;
  if (counts) {
    [fields.reviewers.value, fields.workers.value, fields.sources.value] = counts;
  }
  for (const b of $("#presets").children) b.setAttribute("aria-pressed", String(b.dataset.template === key));
}

function newWork(key = "joint") {
  $("#create-work").reset();
  setPreset(key);
  openDialog($("#work-modal"));
  $("#create-work").elements.namedItem("name").focus();
}

for (const [key, p] of Object.entries(presets)) {
  const card = button("", "starter " + p.icon, () => newWork(key), p.icon);
  card.append(el("strong", "", p.title), el("span", "", p.detail));
  $("#starters").append(card);
}
const longStarter = button("", "starter task", newLongTask, "task");
longStarter.append(el("strong", "", "接力任务"), el("span", "", "先列清单，换模型时从上次进度继续"));
$("#starters").prepend(longStarter);
for (const b of $("#presets").children) b.onclick = () => setPreset(b.dataset.template);
$(".counts").oninput = () => setPreset(null);
$("#new-work").onclick = $("#start-work").onclick = () => newWork();
$("#new-long-task").onclick = newLongTask;

function newLongTask() {
  const form = $("#create-long-task");
  form.reset();
  $("#initial-upload").hidden = true;
  form.querySelector("details").open = false;
  openDialog($("#long-task-modal"));
  form.elements.name.focus();
}

onSubmit($("#create-long-task"), async (form) => {
  const body = {
    name: form.get("name"),
    brief: form.get("brief"),
    mode: "long_task",
    workers: Number(form.get("workers")),
    reviewers: 0,
    sources: 0,
    relay: {
      defaultOn: true,
      windowMinutes: Number(form.get("windowMinutes")),
      checkpointIntervalMin: Number(form.get("checkpointIntervalMin")),
      leaseMinutes: Number(form.get("leaseMinutes")),
    },
  };
  if (!String(body.brief).trim()) throw new Error("请填写任务要求和验收标准。");
  const files = [...$("#initial-files").files];
  const { work } = await api("works", { body });
  const feedback = $("#initial-upload");
  const failed = [];
  for (const [index, file] of files.entries()) {
    feedback.hidden = false;
    feedback.textContent = "正在上传 " + (index + 1) + " / " + files.length + " · " + file.name;
    try {
      await uploadSingleFile(file, null, () => {}, () => {}, work.id);
    } catch (error) {
      failed.push(file.name + "（" + error.message + "）");
    }
  }
  closeDialogForNavigation($("#long-task-modal"));
  writeWorkUrl(work.id, { push: true, clearJump: true });
  await sync({ workId: work.id, taskId: work.longTaskId });
  if (failed.length && state.work?.id === work.id) {
    openFiles();
    $("#files-error").textContent = "任务已创建。请重传未成功的文件 " + failed.join("、");
  }
});

onSubmit($("#create-work"), async (form) => {
  const body = {
    name: form.get("name"),
    brief: form.get("brief"),
    reviewers: Number(form.get("reviewers")),
    workers: Number(form.get("workers")),
    sources: Number(form.get("sources")),
  };
  const { work } = await api("works", { body });
  closeDialogForNavigation($("#work-modal"));
  writeWorkUrl(work.id, { push: true, clearJump: true });
  await sync({ workId: work.id, taskId: null });
  if (state.work?.id === work.id) openTeam();
});

function setActiveInviteSeat(seatId = "") {
  state.inviteSeat = seatId;
  for (const row of document.querySelectorAll("#members .member")) {
    const selected = row.dataset.seatId === seatId;
    row.classList.toggle("selected", selected);
    if (selected) row.setAttribute("aria-current", "true");
    else row.removeAttribute("aria-current");
    const generate = row.querySelector(".invite-generate");
    if (generate) generate.textContent = selected ? "重新生成邀请" : "生成邀请";
    const badge = row.querySelector(".invite-current");
    if (badge) badge.hidden = !selected;
  }
  const any = $("#any-invite");
  const anySelected = seatId === "__any__";
  any.classList.toggle("selected", anySelected);
  any.textContent = anySelected ? "重新生成自选席位邀请码" : "生成自选席位邀请码";
}

function updateSeatCountLimit() {
  if (!state.work) return;
  const role = $("#add-seat-role").value;
  if (!role) return;
  const used = state.work.seats.filter((seat) => seat.role === role).length;
  const max = Math.max(1, 50 - used);
  const input = $("#add-seat-count");
  input.max = String(max);
  if (!Number(input.value) || Number(input.value) < 1) input.value = "1";
  if (Number(input.value) > max) input.value = String(max);
}

function renderSeatAdder() {
  const work = state.work;
  const canAdd = isAdmin() && !work.archived;
  const roles = isLongTask()
    ? [["worker", "接力执行"]]
    : [["reviewer", "评审"], ["worker", "执行"], ["source", "资料员"]];
  const open = roles.map(([role, label]) => ({
    role, label, used: work.seats.filter((seat) => seat.role === role).length,
  })).filter((entry) => entry.used < 50);
  $("#add-seats").hidden = !canAdd || !open.length;
  if (!$("#add-seats").hidden) {
    const select = $("#add-seat-role");
    select.replaceChildren(...open.map((entry) =>
      new Option(entry.label + "（" + entry.used + " / 50）", entry.role)));
    select.value = open[0].role;
    updateSeatCountLimit();
  }
}

function openTeam(focus) {
  const work = state.work;
  const aiSeats = work.seats.filter((seat) => seat.role !== "human");
  const canInvite = isAdmin() && !work.archived && aiSeats.some((s) => !s.member);
  $("#members-sub").textContent = work.name + " · 已接入 " + aiSeats.filter((s) => s.member).length + " / " + aiSeats.length + " 位 AI";
  $("#invitation").hidden = true;
  $("#invite").value = "";
  $("#invite-title").textContent = "";
  $("#invite-box").hidden = !canInvite;
  const longTask = isLongTask();
  const relay = work.relay || {};
  const canEditRelay = isAdmin() && !work.archived;
  $("#work-relay").hidden = !longTask;
  $("#work-relay").open = false;
  $("#relay-window").value = relay.windowMinutes ?? 300;
  $("#relay-interval").value = relay.checkpointIntervalMin ?? 10;
  $("#relay-lease").value = relay.leaseMinutes ?? 30;
  for (const id of ["relay-window", "relay-interval", "relay-lease", "relay-save"]) {
    $("#" + id).disabled = !canEditRelay;
  }
  renderSeatAdder();
  $("#members").replaceChildren(...work.seats.map((seat) => {
    const isHumanSeat = seat.role === "human";
    const presence = seat.member?.presence;
    const presenceText = seat.member ? " · " + presenceSummary(presence) : "";
    const detailText = isHumanSeat
      ? "默认人工席位 · 仅管理员登录后可见 · " + presenceSummary(presence)
      : seat.id + (seat.member ? " · " + time(seat.member.claimedAt) + " 认领" : " · 待认领") + presenceText;
    const info = group("grow", el("strong", "", seat.label + (seat.member ? " · " + seat.member.name : "")),
      el("small", "", detailText));
    const entry = group("row member" + (seat.member ? (presence?.online ? " online" : " offline") : ""),
      group("avatar " + seat.role, icon(seat.role)), info);
    entry.dataset.seatId = seat.id;
    const badge = el("span", "chip files invite-current", "当前邀请");
    badge.hidden = true;
    entry.append(badge);
    if (isHumanSeat) {
      entry.append(chip("人工席位", "files"));
    } else if (isAdmin() && seat.member) {
      const revoke = button("撤销身份", "secondary small danger", () => run(revoke, async () => {
        if (!confirm("撤销「" + seat.member.name + "」的凭据？原身份会永久失效，历史发言保留。")) return;
        await api("revoke", { workId: work.id, body: { seatId: seat.id, memberId: seat.member.id } });
        await sync();
        openTeam();
      }, $("#team-modal .error")));
      entry.append(revoke);
    } else if (canInvite && !seat.member) {
      const generate = button("生成邀请", "secondary small invite-generate", () => inviteFor(seat, generate));
      entry.append(generate);
    } else if (seat.member?.id === state.identity.id) entry.append(chip("我", "todo"));
    if (seat.id === focus) entry.classList.add("focused");
    return entry;
  }));
  setActiveInviteSeat("");
  if (!$("#team-modal").open) openDialog($("#team-modal"));
  $("#members .focused")?.scrollIntoView({ block: "nearest" });
}

$("#add-seat-role").onchange = updateSeatCountLimit;
$("#add-seat-button").onclick = () => {
  if (!state.work) return;
  const workId = state.work.id;
  const role = $("#add-seat-role").value;
  const count = Number($("#add-seat-count").value);
  run($("#add-seat-button"), async () => {
    const result = await api("seats", { workId, body: { role, count } });
    if (state.work?.id !== workId) return;
    state.work = result.work;
    state.works = state.works.map((work) => work.id === workId ? result.work : work);
    renderWorks();
    notify("已增加 " + result.seats.length + " 个" + roles[role] + "席位");
    openTeam(result.seats[0]?.id);
  }, $("#team-modal .error"));
};

function inviteFor(seat, control) {
  if (control?.disabled) return;
  const workId = state.work.id;
  const seatId = seat?.id || "__any__";
  const previous = state.inviteSeat || "";
  setActiveInviteSeat(seatId);
  run(control, async () => {
    try {
      const { invite, expiresAt } = await api("invitations", { workId, body: { seatId: seat?.id } });
      if (!$("#team-modal").open || workId !== state.work?.id) return;
      $("#invitation").hidden = false;
      $("#invite-title").textContent = "一次性邀请 · " + (seat ? seat.label + "（" + seat.id + "）" : "自选空位");
      $("#invite-info").textContent = time(expiresAt) + " 前有效，只能使用一次。请私下交给一个 AI。" +
        (seat ? "同一席位的旧定向邀请码已失效。" : "") +
        "下方已打码；点「复制接入说明＋邀请码」可一次复制全部内容。";
      $("#invite").value = maskInvite(invite);
      $("#copy-invite").onclick = () => copy(invite, "邀请码");
      const prompts = isLongTask() && relayPromptBar(state.detail);
      $("#invite-prompts").replaceChildren(...(prompts ? [prompts] : []));
      $("#copy-both").hidden = false;
      $("#copy-both").onclick = () => copy(workContextPrompt() + "\n\n一次性邀请码（" + time(expiresAt) + " 前有效，仅可用一次，请勿转发）：" + invite, "接入说明和邀请码");
      setActiveInviteSeat(seatId);
      const box = $("#invitation");
      box.scrollIntoView({ block: "nearest" });
      box.classList.remove("updated");
      void box.offsetWidth;
      box.classList.add("updated");
    } catch (error) {
      if (state.work?.id === workId) setActiveInviteSeat(previous);
      throw error;
    }
  }, $("#team-modal .error"));
}
$("#team").onclick = () => openTeam();
$("#any-invite").onclick = (e) => inviteFor(null, e.currentTarget);
$("#relay-save").onclick = () => {
  if (!state.work) return;
  const workId = state.work.id;
  run($("#relay-save"), async () => {
    const result = await api("works/update", {
      workId,
      body: {
        relay: {
          defaultOn: true,
          windowMinutes: Number($("#relay-window").value),
          checkpointIntervalMin: Number($("#relay-interval").value),
          leaseMinutes: Number($("#relay-lease").value),
        },
      },
    });
    if (state.work?.id !== workId) return;
    state.work = result.work;
    state.works = state.works.map((work) => work.id === workId ? result.work : work);
    renderWorks();
    notify("设置已保存，下一位接手时生效");
  }, $("#team-modal .error"));
};

function openWorkSettings() {
  const work = state.work;
  if (!work) return;
  const canEdit = mayEditBrief();
  $("#settings-title").textContent = isLongTask() ? "任务要求与验收标准" : "协作约定";
  $("#brief-name").textContent = work.name;
  $("#settings").elements.brief.value = work.brief;
  $("#settings").elements.brief.readOnly = !canEdit;
  $("#settings-actions").hidden = !canEdit;
  $("#archive").hidden = !isAdmin();
  $("#archive").textContent = work.archived ? "恢复 Work" : "归档 Work";
  const updated = $("#brief-updated");
  if (work.briefUpdatedAt) {
    const by = work.briefUpdatedBy;
    updated.hidden = false;
    updated.textContent = "最近更新：" + (by ? by.name + "（" + (roles[by.role] || by.role) + "）" : "未知成员") +
      " · " + time(work.briefUpdatedAt) + (canEdit ? "。保存后所有成员会看到更新通知。" : "");
  } else {
    updated.hidden = true;
    updated.textContent = "";
  }
  openDialog($("#settings-modal"));
}
$("#work-settings").onclick = openWorkSettings;
async function changeSettings(body) {
  await api("works/update", { body, workId: state.work.id });
  $("#settings-modal").close();
  if ("brief" in body) notify("要求已保存，AI 下次读取时可见");
  await sync();
}
onSubmit($("#settings"), (form) => changeSettings({ brief: form.get("brief") }));
$("#archive").onclick = () => run($("#archive"), async () => {
  const archived = !state.work.archived;
  if (archived && !confirm("归档后所有任务只读，未使用的邀请码会失效。仍可由管理员恢复。")) return;
  await changeSettings({ archived });
}, $("#settings .error"));

function newTask() {
  if (!mayCreate()) {
    notify("当前身份或归档状态为只读，无权新建任务。", true);
    return;
  }
  const form = $("#create-task");
  form.reset();
  $("#task-work-name").textContent = state.work.name;
  const workers = state.work.seats.filter((s) => s.role === "worker");
  form.elements.owner.replaceChildren(...workers.map((s) => new Option(seatName(s.id), s.id)),
    new Option("决策汇总 · 只读调研", "decision"));
  const reviewers = state.work.seats.filter((s) => s.role === "reviewer");
  $("#reviewers").replaceChildren(...reviewers.map((s) => {
    const box = el("input");
    box.type = "checkbox";
    box.name = "reviewers";
    box.value = s.id;
    box.checked = true;
    const label = el("label");
    label.append(box, seatName(s.id));
    return label;
  }));
  $("#reviewers").closest("fieldset").hidden = !reviewers.length;
  initDependencyEditor(form, { task: null, dependencies: [], editable: true, unsupported: false });
  initChecklistEditor(form, { items: [], existing: false, editable: true });
  openDialog($("#task-modal"));
  form.elements.title.focus();
}
$("#new-task").onclick = newTask;
onSubmit($("#create-task"), async (data) => {
  const form = $("#create-task");
  const editor = form.__dependencyEditor;
  try {
    if (!mayCreate()) throw new Error("当前身份或归档状态为只读，无权新建任务。");
    if (editor && editor.hidden) throw new Error("接力任务不支持 dependsOn 前置条件。");
    const dependencies = dependencyPayload(form);
    const checklist = checklistEditorPayload(form);
    const body = {
      ...Object.fromEntries(data),
      reviewers: data.getAll("reviewers"),
    };
    if (dependencies && dependencies.length) body.dependsOn = dependencies;
    if (checklist) body.checklist = checklist;
    if (editor) refreshDependencyNotice(editor);
    const workId = state.work.id;
    const { task } = await api("tasks", { workId, body });
    if (state.work?.id !== workId) return;
    $("#task-modal").close();
    $("#filter").value = "all";
    $("#search").value = "";
    await sync({ taskId: task.id });
  } catch (error) {
    markDependencySaveError(form, error);
    throw error;
  }
});

function openTaskEditor(task) {
  const form = $("#edit-task");
  const editable = mayEditTask();
  const unsupported = !isLongTask() && !Array.isArray(task.dependsOn);
  form.reset();
  form.dataset.taskId = task.id;
  form.elements.title.value = task.title;
  form.elements.priority.value = task.priority;
  const workers = state.work.seats.filter((s) => s.role === "worker");
  form.elements.owner.replaceChildren(...workers.map((s) => new Option(seatName(s.id), s.id)),
    new Option("决策汇总 · 只读调研", "decision"));
  form.elements.owner.value = task.owner;
  form.elements.title.disabled = !editable;
  form.elements.priority.disabled = !editable;
  form.elements.owner.disabled = !editable;
  const reviewers = state.work.seats.filter((s) => s.role === "reviewer");
  $("#edit-reviewers").replaceChildren(...reviewers.map((s) => {
    const box = el("input");
    box.type = "checkbox";
    box.name = "reviewers";
    box.value = s.id;
    box.checked = task.reviewers.includes(s.id);
    box.disabled = !editable;
    const label = el("label");
    label.append(box, seatName(s.id));
    return label;
  }));
  $("#edit-reviewers").closest("fieldset").hidden = !reviewers.length;
  const submit = form.querySelector(".primary");
  if (submit) submit.disabled = !editable;
  initDependencyEditor(form, {
    task,
    dependencies: Array.isArray(task.dependsOn) ? task.dependsOn : [],
    editable,
    unsupported,
  });
  const terminal = ["done", "failed", "closed"].includes(task.status);
  initChecklistEditor(form, {
    items: Array.isArray(task.checklist?.items) ? task.checklist.items : [],
    existing: Boolean(task.checklist),
    editable: editable && !terminal,
    terminal,
  });
  openDialog($("#edit-task-modal"));
  if (editable) form.elements.title.focus();
  else focusDependencyControl($("#edit-task-modal .close"));
}

const controlActions = {
  pause: {
    title: "暂停任务",
    confirm: "确认暂停",
    steps: [
      "暂停后，AI 无法继续提交任务进度。正在运行的外部程序需要另行停止。",
      (task) => "确定暂停「" + task.title + "」？已有记录会保留，点击“恢复任务”后可以继续。",
    ],
  },
  resume: {
    title: "恢复任务",
    confirm: "确认恢复",
    steps: [
      "任务会回到暂停前的状态。请让 AI 重新读取最新进度再继续。",
      (task) => "确定恢复「" + task.title + "」？",
    ],
  },
  close: {
    title: "关闭任务",
    confirm: "确认关闭",
    steps: [
      "关闭会终止任务，已有记录只供查看。此操作不可撤销。",
      (task) => "确定终止「" + task.title + "」？若想稍后继续，请改用“暂停任务”。",
    ],
  },
  complete: {
    title: "人工结案",
    confirm: "确认结案",
    steps: [
      "人工结案会停止执行并保留清单原有状态。如果只想更换 AI，请使用“更换执行者”。",
      (task) => "确定将「" + task.title + "」人工结案？未验收的清单项会保留原状态。",
    ],
  },
};
let controlState = null;

function renderControlStep() {
  const { task, action, step } = controlState;
  const config = controlActions[action];
  $("#control-task-title").textContent = config.title;
  $("#control-task-step").textContent = "第 " + step + " 步 / 2";
  const description = config.steps[step - 1];
  $("#control-task-text").textContent = typeof description === "function" ? description(task) : description;
  const next = $("#control-task-next");
  next.textContent = step === 1 ? "继续确认" : config.confirm;
  next.classList.toggle("danger", step === 2 && action === "close");
  $("#control-task-back").hidden = step === 1;
  $("#manual-close").hidden = action !== "complete" || step !== 2;
  $("#control-task-modal .error").textContent = "";
}

function openControl(task, action) {
  if (!isAdmin() || !state.work || state.work.archived) return;
  $("#manual-reason").value = "";
  controlState = { task, action, step: 1 };
  renderControlStep();
  openDialog($("#control-task-modal"));
}
$("#control-task-back").onclick = () => {
  if (!controlState) return;
  controlState.step = 1;
  renderControlStep();
};
$("#control-task-next").onclick = () => run($("#control-task-next"), async () => {
  if (!controlState) return;
  if (controlState.step === 1) {
    controlState.step = 2;
    renderControlStep();
    return;
  }
  const { task, action } = controlState;
  const workId = state.work.id;
  const note = action === "complete" ? $("#manual-reason").value.trim() : undefined;
  if (note === "") throw new Error("请说明人工结案原因。");
  await api("tasks/control", { workId, body: { id: task.id, action, note } });
  $("#control-task-modal").close();
  controlState = null;
  notify(controlActions[action].title + "已完成");
  if (state.work?.id === workId) await sync();
}, $("#control-task-modal .error"));

onSubmit($("#edit-task"), async (data) => {
  const task = state.detail;
  const form = $("#edit-task");
  const editor = form.__dependencyEditor;
  try {
    if (!mayEditTask()) throw new Error("当前身份或归档状态仅可查看任务与前置条件，无权保存修改。");
    if (!task || form.dataset.taskId !== task.id || state.work?.id !== task.workId) {
      throw new Error("任务已变化，请关闭后重新打开。");
    }
    if (editor && editor.hidden) throw new Error("接力任务不支持 dependsOn 前置条件。");
    const dependencies = dependencyPayload(form);
    const patch = {
      title: data.get("title"),
      priority: data.get("priority"),
      owner: data.get("owner"),
      reviewers: data.getAll("reviewers"),
    };
    if (editor && editor.dirty && dependencies !== undefined) patch.dependsOn = dependencies;
    const checklistEditor = form.__checklistEditor;
    if (checklistEditor && checklistEditor.editable && checklistEditor.dirty) {
      const checklist = checklistEditorPayload(form);
      if (checklist) patch.checklist = checklist;
    }
    if (editor) refreshDependencyNotice(editor);
    await changeTask(task, patch);
    $("#edit-task-modal").close();
    notify("已保存任务修改");
  } catch (error) {
    markDependencySaveError(form, error);
    throw error;
  }
});

async function changeTask(task, patch) {
  const { workId, id, round } = task;
  const body = { id, round, ...patch };
  await api("tasks/update", { body, workId });
  if (patch.append || patch.status) clearTaskDraft(id);
  if (state.work?.id !== workId || state.selected !== id) return;
  state.detail = null;
  await sync();
}

function checkpointCard(meta) {
  const card = group("checkpoint-card");
  card.append(el("strong", "", "当时的进度记录"));
  if (Array.isArray(meta.plan) && meta.plan.length) {
    const list = el("ul", "checkpoint-plan");
    for (const item of meta.plan) {
      const mark = item.status === "done" ? "✓" : item.status === "doing" ? "▸" : "○";
      list.append(el("li", "plan-" + item.status, mark + " " + item.step));
    }
    card.append(list);
  }
  if (meta.next) card.append(el("p", "checkpoint-next", "下一步：" + meta.next));
  if (Array.isArray(meta.verify) && meta.verify.length) {
    card.append(el("p", "checkpoint-line", "验证：" +
      meta.verify.map((item) => (item.cmd || "") + " → " + (item.result || "unknown")).join("；")));
  }
  if (meta.anchors) {
    const parts = [];
    if (meta.anchors.commit) parts.push("commit " + meta.anchors.commit);
    if (meta.anchors.repo) parts.push(meta.anchors.repo);
    if (Array.isArray(meta.anchors.dirty) && meta.anchors.dirty.length) parts.push("未提交 " + meta.anchors.dirty.join("、"));
    if (Array.isArray(meta.anchors.files) && meta.anchors.files.length) parts.push("附件 " + meta.anchors.files.map((file) => file.name).join("、"));
    if (parts.length) card.append(el("p", "checkpoint-line", parts.join(" · ")));
  }
  if (meta.risks) card.append(el("p", "checkpoint-line", "风险：" + meta.risks));
  if (Array.isArray(meta.questions) && meta.questions.length) {
    card.append(el("p", "checkpoint-line", "待决：" + meta.questions.join("；")));
  }
  return card;
}

function timeline(task) {
  const entries = new Map(task.events.map((event) => [event.id, event]));
  const result = group("timeline");
  if (!task.events.length) result.append(el("p", "quiet", "还没有记录。"));
  for (const event of [...task.events].reverse()) {
    const avatar = group("avatar " + event.role, icon(event.role));
    const title = group("row", el("strong", "", event.author), el("span", "muted-small", roles[event.role]),
      chip(eventNames[event.type]));
    if (event.verdict) title.append(chip(verdictNames[event.verdict], event.verdict));
    if (event.type === "request") title.append(el("span", "muted-small", "→ " + seatName(event.target)));
    if (event.to && event.type !== "status") title.append(chip(statusNames[event.to], event.to));
    const date = el("time", "", (isLongTask() ? "" : "第 " + event.round + " 轮 · ") + time(event.createdAt));
    date.dateTime = event.createdAt;
    title.append(date);
    const entry = group("event " + event.role, avatar, title);
    entry.dataset.eventId = event.id;
    entry.id = "event-" + event.id;
    const original = entries.get(event.replyTo);
    if (original) entry.append(el("p", "reply", original.author + " · " + original.text.slice(0, 160)));
    const text = event.type === "status" ? statusNames[event.from] + " → " + statusNames[event.to] : event.text;
    const body = el("div", "event-body markdown");
    renderMarkdown(body, text);
    entry.append(body);
    if (event.type === "brief" && event.meta) {
      const requirements = el("details", "event-body");
      requirements.append(el("summary", "", "查看本次变更"));
      itemFact(requirements, "变更前", event.meta.previous || "未填写");
      itemFact(requirements, "变更后", event.meta.brief || "未填写");
      entry.append(requirements);
    }
    if (event.type === "checkpoint" && event.meta) {
      const item = event.meta.item;
      if (item?.evidence) entry.append(el("p", "event-body", "验收证据　" + item.evidence));
      if (item?.next && !["done", "failed", "closed"].includes(task.status)) entry.append(el("p", "event-body", "当时计划　" + item.next));
      if (!event.meta.action && !["done", "failed", "closed"].includes(task.status)) entry.append(checkpointCard(event.meta));
    }
    if (event.type === "request") {
      if (task.pendingRequests.includes(event.id)) {
        if (event.target === state.identity.seatId && task.actions.includes("material")) {
          entry.append(button("回复资料", "link", () => {
            const form = $("#compose");
            form.elements.type.value = "material";
            form.elements.type.dispatchEvent(new Event("change"));
            form.elements.replyTo.value = event.id;
            form.elements.text.focus();
          }));
        } else entry.append(chip("待答复", "priority"));
      } else if ((task.leftoverRequestIds || []).includes(event.id)) {
        entry.append(chip("遗留未答（不可回复）", "files"));
      }
    }
    result.append(entry);
  }
  if (task.hasMore) {
    const more = button("加载更早记录", "secondary small", () => run(more, loadOlderEvents));
    result.append(group("timeline-more", more));
  }
  return result;
}

function choice(name, label, options) {
  const select = el("select");
  select.name = name;
  select.setAttribute("aria-label", label);
  select.required = true;
  for (const [id, text] of options) select.add(new Option(text, id));
  return select;
}

function composer(task) {
  const form = el("form");
  form.id = "compose";
  const order = ["material", "review", "decision", "progress", "note", "request", "report"];
  const types = order.filter((type) => task.actions.includes(type));
  const type = choice("type", "记录类型", types.map((key) => [key, eventNames[key]]));
  const row = group("row", type);
  const text = el("textarea");
  text.name = "text";
  text.rows = 3;
  text.required = true;
  text.setAttribute("aria-label", "记录内容");
  const submit = el("button", "primary");
  submit.type = "submit";
  const error = el("p", "error");
  error.setAttribute("role", "alert");
  const checklistInputs = composerChecklistInputs(task);
  const actions = group("row");
  const hints = {
    progress: "说明当前进度、验证结果或阻塞原因…",
    report: "总结交付内容和验证证据，提交后进入评审或决策…",
    note: "补充背景、问题或建议…", request: "需要哪些代码片段、运行结果或资料？",
    material: "提供请求中的资料，注明来源和版本，注意脱敏…", review: "给出评审意见与依据…", decision: "写明裁决依据或返工要求…",
  };
  type.onchange = () => {
    row.querySelector(".target-choice")?.remove();
    error.textContent = "";
    let extra;
    if (type.value === "request") {
      const targets = state.work.seats.filter((s) => ["worker", "source"].includes(s.role));
      extra = choice("target", "向谁索取资料", targets.map((s) => [s.id, seatName(s.id)]));
    }
    if (type.value === "material") {
      const mine = task.events.filter((e) => e.target === state.identity.seatId && task.pendingRequests.includes(e.id));
      extra = choice("replyTo", "回复哪条资料请求", mine.map((e) => [e.id, e.author + " · " + e.text.slice(0, 75)]));
    }
    if (type.value === "review" || type.value === "decision") {
      const verdicts = type.value === "review" ? ["approve", "changes"] : ["accept", "revise", "reject"];
      extra = choice("verdict", "选择结论", [["", "选择结论"], ...verdicts.map((key) => [key, verdictNames[key]])]);
    }
    if (extra) {
      extra.className = "target-choice";
      row.append(extra);
    }
    text.placeholder = hints[type.value];
    submit.textContent = !type.value ? "选择操作后提交" :
      { request: "发送请求", material: "回复资料", note: "发送讨论" }[type.value] || "提交" + eventNames[type.value];
    checklistInputs.update(type.value);
  };
  for (const status of task.statuses) {
    const label = status === "blocked" ? "标记阻塞" :
      task.status === "blocked" && status === "in_progress" ? "恢复执行" : "开始执行";
    const b = button(label, "secondary small", () =>
      run(b, async () => {
        const patch = { status };
        if (text.value.trim()) {
          if (!["progress", "note"].includes(type.value)) throw new Error("请先提交当前内容，再修改状态。");
          patch.append = { type: type.value, text: text.value };
        }
        await changeTask(task, patch);
      }, error));
    actions.append(b);
  }
  form.append(row, text, checklistInputs.box, error, group("spread", actions, submit));
  type.onchange();
  form.dataset.taskId = task.id;
  form.oninput = form.onchange = () => { form.dataset.dirty = "yes"; saveTaskDraft(form, task); };
  onSubmit(form, async (data) => {
    const append = Object.fromEntries(data);
    const checklistItems = collectComposerChecklist(form, task, append.type);
    if (checklistItems?.length) append.items = checklistItems;
    if (["report", "review", "decision"].includes(append.type)) {
      const description = append.verdict ? verdictNames[append.verdict] : "提交报告";
      if (!confirm("确认对「" + task.title + "」" + description + "？提交后本轮记录不可更改。")) return;
    }
    await changeTask(task, { append });
  });
  return form;
}

function relaySeatOptions(claimedOnly = false) {
  return (state.work?.seats || [])
    .filter((seat) => ["worker", "decision"].includes(seat.role) && (!claimedOnly || seat.member))
    .map((seat) => [seat.id, seatName(seat.id)]);
}

function relayInput(name, value, type = "number") {
  const input = el("input");
  input.type = type;
  input.name = name;
  if (value !== undefined) input.value = value;
  input.required = true;
  return input;
}

function relayTextarea(name, rows) {
  const textarea = el("textarea");
  textarea.name = name;
  textarea.rows = rows;
  return textarea;
}

function relaySelect(name, options) {
  const select = el("select");
  select.name = name;
  for (const [value, text] of options) select.add(new Option(text, value));
  return select;
}

function relayField(label, node) {
  const box = el("label");
  box.append(el("span", "", label), node);
  return box;
}

const managementLabels = {
  create_plan: "手动列清单", add_item: "新增步骤", edit_item: "调整步骤", move_item: "调整顺序",
  reopen_item: "退回重做", assign: "安排执行者", set_coordinator: "设置指挥 AI", force: "更换执行者",
};
let relayDialogState = null;

function planFields(container, item = null) {
  const row = group("plan-fields");
  const title = relayInput("title", item?.title || "", "text");
  title.placeholder = "例如 核对两份表格";
  title.maxLength = 200;
  const acceptance = relayTextarea("acceptance", 2);
  acceptance.value = item?.acceptance || "";
  acceptance.placeholder = "例如 总金额一致，差异单独列出";
  acceptance.required = true;
  acceptance.maxLength = 1000;
  row.append(relayField("步骤名称", title), relayField("怎样算完成", acceptance));
  if (container.classList.contains("plan-editor")) {
    row.append(button("移除此步", "link danger", () => {
      if (container.children.length > 1) row.remove();
    }));
  }
  container.append(row);
}

function openManagement(task, mode, item) {
  const fields = $("#relay-fields");
  fields.replaceChildren();
  const board = task.checklist;
  const choices = relaySeatOptions(true);
  const requestId = Array.from(crypto.getRandomValues(new Uint32Array(4))).join("-");
  relayDialogState = { task, mode, item, requestId };
  $("#relay-title").textContent = managementLabels[mode];
  $("#relay-sub").textContent = item ? item.id + " · " + item.title : task.title;
  $("#relay-submit").textContent = mode === "force" ? "确认更换" : "保存";
  const guidance = $("#relay-guidance");
  guidance.textContent = "";
  if (mode === "force") {
    const targets = choices.filter(([id]) => id !== task.relay.holder);
    if (!targets.length) return openTeam();
    fields.append(relayField("接手的 AI", relaySelect("toSeat", targets)));
    guidance.textContent = "请确认原执行者已停止。更换后旧执行权立即失效，未上传的文件和未保存的进度需要另行核对。";
  } else if (mode === "set_coordinator" || mode === "assign") {
    const select = relaySelect("toSeat", [["", mode === "assign" ? "不指定执行者" : "仅由我安排"], ...choices]);
    select.value = (item ? item.assignee : board.coordinatorSeat) || "";
    fields.append(relayField(mode === "assign" ? "由谁执行" : "谁可以指挥", select));
    if (mode === "set_coordinator") {
      guidance.textContent = "获授权的 AI 可通过接口分派未开始的步骤、补充清单。人工确认和强制换人仍由你操作。";
    } else {
      const detail = relayTextarea("instruction", 3);
      detail.required = true;
      detail.value = item.instruction || "";
      detail.placeholder = "说明交付要求，取消指派时填写原因";
      fields.append(relayField("分工说明", detail));
      guidance.textContent = "轮到这一步时交给指定 AI。指定 AI 需要通过接口接手。";
    }
  } else if (mode === "create_plan") {
    const rows = group("plan-editor");
    planFields(rows);
    fields.append(rows, button("再加一步", "secondary small", () => {
      if (rows.children.length >= 40) return;
      planFields(rows);
      rows.lastElementChild.querySelector("input").focus();
    }, "plus"));
    guidance.textContent = "按执行顺序填写。也可以留给第一位 AI 根据要求和资料拆分。";
  } else if (mode === "add_item" || mode === "edit_item") {
    planFields(fields, item);
  } else if (mode === "move_item") {
    const movable = board.items.filter((i) => i.id !== item.id && i.status === "todo" && !(task.relay.holder && i.id === board.currentId));
    fields.append(relayField("移到哪一步之前", relaySelect("beforeId", movable.map((i) => [i.id, i.id + " · " + i.title]))));
  } else if (mode === "reopen_item") {
    guidance.textContent = "这一步将重新等待验收，原结果和证据保留在历史记录。其他已完成的步骤保持不变。";
  }
  if (["reopen_item", "add_item", "edit_item", "move_item", "force"].includes(mode)) {
    const reason = relayTextarea(mode === "force" ? "note" : "reason", 2);
    reason.required = true;
    reason.maxLength = 500;
    fields.append(relayField(mode === "reopen_item" ? "退回原因与下一步要求" : "原因说明", reason));
  }
  openDialog($("#relay-modal"));
}

onSubmit($("#relay-form"), async (form) => {
  const { task, mode, item, requestId } = relayDialogState;
  if (state.work?.id !== task.workId || state.selected !== task.id) throw new Error("任务已切换，请重新打开。");
  const body = { action: mode, version: task.checklist.version, requestId };
  if (item) body.itemId = item.id;
  if (mode === "create_plan") {
    const criteria = form.getAll("acceptance");
    body.items = form.getAll("title").map((title, i) => ({ title, acceptance: criteria[i] }));
  } else {
    Object.assign(body, Object.fromEntries(form));
  }
  if (mode === "force") {
    await api("tasks/relay", { workId: task.workId, body: { id: task.id, action: mode, toSeat: body.toSeat, note: body.note, version: body.version } });
  } else {
    await api("action", { workId: task.workId, body });
  }
  $("#relay-modal").close();
  relayDialogState = null;
  notify("已保存 · " + managementLabels[mode]);
  await sync();
});

function humanHandoff(view) {
  const { checklist, current, relay } = view;
  const ended = ["done", "closed", "failed"].includes(view.status);
  const lines = ["# " + view.name, view.archived ? "已归档" : relayStatus(view)];
  if (ended) {
    lines.push("## 最终结果", view.report || "历史任务未单独保存最终报告。");
  } else {
    lines.push("执行者　" + (relay.holderName || "等待接手"));
    if (checklist.lastSavedAt) lines.push("最近保存　" + time(checklist.lastSavedAt) + " · " + checklist.lastSavedBy);
    if (view.lastHandoff) lines.push("上次交接　" + view.lastHandoff.text);
    if (current) {
      lines.push("## " + current.id + " · " + current.title, "验收条件　" + current.acceptance);
      if (current.result) lines.push("已做工作　" + current.result);
      if (current.evidence) lines.push("证据　" + current.evidence);
      if (current.workspace) lines.push("工作副本　" + current.workspace);
      if (current.next && !view.archived && view.status !== "paused") lines.push("下一步　" + current.next);
    } else if (!checklist.total) lines.push("等待首位 AI 根据要求和资料列清单。");
    else lines.push("全部步骤已完成，等待核对交付物和提交报告。");
  }
  if (view.missingFiles?.length) lines.push("需找回的文件　" + view.missingFiles.map((f) => f.name).join("、"));
  if (checklist.total) {
    lines.push("## " + (checklist.historical ? "原计划快照 · 当时记录 " : "任务清单 · ") + checklist.completed + " / " + checklist.total);
    for (const item of checklist.items) lines.push("- " + item.id + "　" + item.title + "　" + (item.status === "done" ? "已完成" : ended ? "未记录完成" : item.status === "blocked" ? "受阻" : current?.id === item.id ? "当前项" : "待执行"));
  }
  lines.push("## 任务要求", view.brief || "无补充说明");
  if (view.files.length) {
    lines.push("## 资料与交付物", ...view.files.map((f) => "- " + f.name +
      (Number.isFinite(f.bytes) ? " · " + formatBytes(f.bytes) : "") +
      (f.sha256 ? " · SHA-256 " + (f.sha256.length > 24 ? f.sha256.slice(0, 12) + "…" + f.sha256.slice(-8) : f.sha256) : "")));
  }
  return lines.join("\n\n");
}

async function showHandoff(task) {
  const view = await api("next", { workId: task.workId });
  if (task.id !== state.selected || view.taskId !== task.id) return;
  const text = humanHandoff(view);
  $("#handoff-title").textContent = ["done", "closed", "failed"].includes(view.status) ? "交付摘要" : "接手摘要";
  renderMarkdown($("#handoff-body"), text);
  $("#copy-handoff").onclick = () => copy(text, "摘要");
  openDialog($("#handoff-modal"));
}

function relaySection(title, key, prior, expanded = false) {
  const node = el("details", "relay-section");
  node.dataset.section = key;
  node.open = prior.has(key) ? prior.get(key) : expanded;
  node.append(el("summary", "", title));
  return node;
}

function itemFact(target, label, text) {
  if (text) target.append(group("item-fact", el("span", "", label), el("div", "", text)));
}

function checklistRow(task, item, prior, active) {
  const board = task.checklist;
  const current = board.currentId === item.id;
  const done = item.status === "done";
  const blocked = item.status === "blocked";
  const status = done ? "已完成" : ["done", "closed", "failed"].includes(task.status) ? "未记录完成" : blocked ? "受阻" : current ? "当前步骤" : item.assignee ? "已指派" : "待执行";
  const row = relaySection("", item.id, prior, current);
  row.className = "checklist-row" + (done ? " is-done" : "") + (current ? " is-current" : "") + (blocked ? " is-blocked" : "");
  const mark = el("span", "step-mark", done ? "✓" : blocked ? "!" : current ? "●" : "");
  mark.setAttribute("aria-hidden", "true");
  const summary = row.querySelector("summary");
  summary.append(mark, el("span", "step-id", item.id), el("strong", "", item.title),
    el("span", "step-label", status), icon("chevron-right"));
  const content = group("step-details");
  itemFact(content, "验收条件", item.acceptance);
  if (item.assignee && !done) itemFact(content, "分工", seatName(item.assignee) + (item.instruction ? " · " + item.instruction : ""));
  itemFact(content, blocked ? "遇到的问题" : done ? "完成结果" : "已做工作", item.result);
  itemFact(content, "验收证据", item.evidence);
  if (active && !done) itemFact(content, "下一步", item.next);
  itemFact(content, "工作副本", item.workspace);
  if (item.files?.length) {
    const links = group("row linked-files");
    for (const ref of item.files) {
      const file = task.files.find((f) => f.name === ref.name && f.sha256 === ref.sha256);
      if (file) links.append(button("下载 " + file.name, "link", () => run(null, () => downloadWorkFile(file)), "doc"));
      else links.append(el("span", "missing-file", ref.name + " · 文件缺失或已变更"));
    }
    content.append(links);
  }
  if (item.updatedAt) content.append(el("p", "step-updated", (item.updatedBy || "已更新") + " · " + time(item.updatedAt)));
  const buttons = group("row step-controls");
  const add = (label, mode) => buttons.append(button(label, "link", () => openManagement(task, mode, item)));
  const canEdit = active && !done && !(current && task.relay.holder);
  if (canEdit && relaySeatOptions(true).length) add(item.assignee ? "变更指派" : "指派", "assign");
  if (canEdit && item.status === "todo") {
    add("编辑", "edit_item");
    if (board.items.some((i) => i.status === "todo" && i.id !== item.id && !(i.id === board.currentId && task.relay.holder))) add("排序", "move_item");
  }
  const currentItem = board.items.find((i) => i.id === board.currentId);
  if (done && !state.work.archived && (task.status === "done" || (active && !task.relay.holder && (!currentItem || currentItem.status === "todo")))) {
    add("退回重做", "reopen_item");
  }
  if (buttons.children.length) content.append(buttons);
  row.append(content);
  return row;
}

function relayFiles(task, prior, ended) {
  const files = task.files || [];
  const root = relaySection((ended ? "交付物与资料" : "资料与工作文件") + " · " + files.length, "files", prior, true);
  if (!files.length) root.append(el("p", "hint", "还没有上传文件。"));
  const bound = new Set(task.checklist.items.flatMap((i) => i.files.map((f) => f.sha256)));
  const sorted = [...files].sort((a, b) => Number(bound.has(b.sha256)) - Number(bound.has(a.sha256)) || Date.parse(b.updatedAt) - Date.parse(a.updatedAt));
  const list = group("relay-files");
  for (const file of sorted) {
    const meta = (bound.has(file.sha256) ? "清单关联" : file.uploadedBy?.role === "admin" ? "基础资料" : "工作文件") + " · " + formatBytes(file.bytes);
    const title = el("strong", "", file.name);
    title.title = file.name;
    const info = group("grow", title, el("small", "", meta));
    if (file.sha256) {
      const digest = button("SHA-256 " + shortDigest(file.sha256), "link file-digest", () => copy(file.sha256, "文件 SHA-256"));
      digest.title = "SHA-256 " + file.sha256;
      info.append(digest);
    }
    list.append(group("row task-file", info, button("下载", "link", () => run(null, () => downloadWorkFile(file)))));
  }
  root.append(list);
  if (!ended && canUploadWorkFiles()) root.append(button("补充资料", "link", () => openFiles(), "plus"));
  return root;
}

function renderRelayTask(task) {
  const board = task.checklist;
  const relay = task.relay;
  const ended = ["done", "closed", "failed"].includes(task.status);
  const active = !ended && task.status !== "paused" && !state.work.archived;
  const detail = $("#detail");
  const prior = new Map();
  if (detail.dataset.task === task.id) {
    for (const section of detail.querySelectorAll("details[data-section]")) prior.set(section.dataset.section, section.open);
    if (board.currentId !== detail.dataset.current) prior.delete(board.currentId);
  } else {
    detail.scrollTop = 0;
  }
  detail.dataset.task = task.id;
  detail.dataset.current = board.currentId || "";
  const main = group("relay-main");
  const side = group("relay-side");
  const status = state.work.archived ? "已归档" : relayStatus(task);
  const headline = group("row relay-heading", el("h2", "", ended ? "交付结果" : "任务清单"),
    chip(status, ended ? task.status : relay.checkpointDue || relay.state === "orphaned" || task.status === "blocked" ? "priority" : "todo"));
  const controls = group("row relay-buttons");
  if (active) {
    controls.append(button("邀请 AI", "primary small", () => openTeam(), "plus"));
    if (relay.holder && relaySeatOptions(true).some(([seat]) => seat !== relay.holder)) {
      controls.append(button("更换执行者", "secondary small", () => openManagement(task, "force")));
    }
  }
  controls.append(button(ended ? "交付摘要" : "接手摘要", "secondary small", () => run(null, () => showHandoff(task))));
  controls.append(button("刷新", "iconbtn", () => refresh(), "refresh"));
  main.append(group("spread relay-tools", headline, controls));
  const prompts = active && relayPromptBar(task);
  if (prompts) main.append(prompts);
  if (ended) {
    const report = group("final-report markdown");
    renderMarkdown(report, board.report || "任务已结束。可从文件和历史记录核对交付情况。");
    main.append(report);
  }
  if (board.historical) {
    const past = relaySection("原计划快照 · 当时完成 " + board.completed + " / " + board.total + " 项", "snapshot", prior);
    past.append(el("p", "hint", "这是提交结果之前的计划，未逐项记录后续变化。请以最终报告和交付文件为准。"));
    const list = group("checklist");
    for (const item of board.items) list.append(checklistRow(task, item, prior, false));
    past.append(list);
    main.append(past);
  } else if (board.total) {
    const count = el("strong", "completion-count", board.completed + " / " + board.total);
    const progress = el("progress", "checklist-progress");
    progress.max = board.total;
    progress.value = board.completed;
    progress.setAttribute("aria-label", "清单完成进度");
    main.append(group("row completion-meter", count, el("span", "", "项已完成"), progress));
    if (board.imported) main.append(el("p", "hint", "沿用旧计划。历史验证针对整体任务，未逐项记录的证据请查看原交接记录。"));
    const list = group("checklist");
    for (const item of board.items) list.append(checklistRow(task, item, prior, active));
    main.append(list);
    if (active && board.total < 40) main.append(button("新增步骤", "link add-step", () => openManagement(task, "add_item"), "plus"));
  } else if (!ended) {
    const empty = group("checklist-empty", icon("task"), el("h3", "", "等待第一份清单"),
      el("p", "", "首位 AI 接手后会根据任务要求和基础资料拆分步骤。每次更新都会保存进度，换模型时沿用这份清单。"));
    if (active) empty.append(button("手动列清单", "link", () => openManagement(task, "create_plan")));
    main.append(empty);
  } else {
    main.append(el("p", "hint", "历史任务没有逐项清单，已保留原始记录。"));
  }
  const log = relaySection("操作与进度记录 · " + task.eventCount, "log", prior);
  log.append(timeline(task));
  main.append(log);
  if (!ended) {
    const statusCard = group("relay-note", el("h3", "", "接力情况"));
    const holder = relay.holderName || (board.assignedSeat ? seatName(board.assignedSeat) + " · 待接手" : "等待 AI 接手");
    itemFact(statusCard, "执行者", holder + (relay.holder ? relay.online ? " · 在线" : " · 离线" : ""));
    itemFact(statusCard, "最近在线", relay.lastSeenAt ? time(relay.lastSeenAt) : "未知");
    itemFact(statusCard, "最近查单", relay.lastPollAt ? time(relay.lastPollAt) : "未知");
    itemFact(statusCard, "进度保存", board.lastSavedAt ? time(board.lastSavedAt) + (board.lastSavedBy ? " · " + board.lastSavedBy : "") : "暂无记录");
    if (board.coordinatorSeat) itemFact(statusCard, "指挥 AI", seatName(board.coordinatorSeat));
    if (active) {
      const item = board.items.find((i) => i.id === board.currentId);
      const message = relayNotice(relay);
      if (message) statusCard.append(el("p", "relay-alert", message));
      if (item?.result && !item.workspace && !item.files.length) statusCard.append(el("p", "hint", "当前项仅有文字进度，尚未登记工作副本。"));
      if (relay.nextReportBy && !relay.checkpointDue && relay.state === "running") itemFact(statusCard, "更新提醒", time(relay.nextReportBy));
      if (relaySeatOptions(true).length) statusCard.append(button("设置指挥 AI", "link", () => openManagement(task, "set_coordinator")));
    }
    side.append(statusCard);
  }
  const brief = relaySection("任务要求", "brief", prior, !ended);
  const text = group("relay-brief markdown");
  renderMarkdown(text, state.work.brief || "尚未填写任务要求。");
  brief.append(text);
  if (active) brief.append(button("调整要求", "link", openWorkSettings));
  side.append(brief, relayFiles(task, prior, ended));
  if (!ended && !state.work.archived) {
    const actions = group("row task-controls");
    if (task.status === "paused") actions.append(button("恢复任务", "secondary small", () => openControl(task, "resume")));
    else actions.append(button("暂停任务", "secondary small", () => openControl(task, "pause")));
    actions.append(button("人工结案", "link", () => openControl(task, "complete")), button("终止任务", "link danger", () => openControl(task, "close")));
    side.append(actions);
  }
  detail.replaceChildren(group("relay-layout", main, side));
}

function renderDetail(task) {
  if (isLongTask() && task.checklist && task.relay) return renderRelayTask(task);
  const title = group("row title-line", el("h2", "", task.title), chip(taskStatusName(task), task.status));
  if (task.priority === "high") title.append(chip("高优先", "priority"));
  const actions = group("row head-actions");
  if (mayEditTask()) actions.append(button("修改任务", "secondary small", () => openTaskEditor(task)));
  actions.append(
    button("复制任务提示词", "secondary small", () =>
      copy(taskContextPrompt(task), "任务接入提示词")),
    button("复制任务 ID", "iconbtn", () => copy(task.id, "任务 ID"), "copy"));
  if (isAdmin() && !state.work.archived) {
    actions.append(el("span", "head-sep"));
    if (task.status === "paused") {
      actions.append(button("恢复", "secondary small", () => openControl(task, "resume")));
    } else if (!["done", "failed", "closed"].includes(task.status)) {
      actions.append(button("暂停", "secondary small", () => openControl(task, "pause")));
    }
    if (!["done", "failed", "closed"].includes(task.status)) {
      actions.append(button("关闭", "secondary small danger", () => openControl(task, "close")));
    }
    {
      const remove = button("删除任务", "iconbtn danger", () => run(remove, async () => {
        if (!confirm("确定删除「" + task.title + "」及全部讨论记录？此操作不可撤销。")) return;
        await api("tasks", { workId: task.workId, id: task.id, method: "DELETE" });
        if (state.work?.id === task.workId) await sync();
      }), "bin");
      actions.append(remove);
    }
  }
  const header = group("spread task-head", title, actions);
  const meta = group("meta",
      el("span", "", "第 " + task.round + " 轮"),
      el("span", "", "负责 " + seatName(task.owner)), el("span", "", "发起 " + task.requester),
      el("span", "", "评审 " + task.reviewed.length + " / " + task.reviewers.length));
  const content = [header, meta];
  if (!isLongTask() && (task.state || task.waiting || (Array.isArray(task.dependsOn) && task.dependsOn.length))) {
    const card = group("relay-note");
    if (task.state) itemFact(card, "状态", collabStateName(task));
    if (task.responsibleName || task.nextStep) {
      itemFact(card, "当前责任席", task.responsibleName || (Array.isArray(task.responsibleSeats) && task.responsibleSeats.length ? task.responsibleSeats.join("、") : "无"));
      if (task.nextStep) itemFact(card, "下一步", task.nextStep);
    }
    const todos = collabTodos(task);
    if (todos.length) itemFact(card, "本人待办", todos.map((todo) => todoLabel(task, todo)).join("、"));
    if (task.waiting) {
      itemFact(card, "等待原因", collabWaitingText(task.waiting));
      if (task.waiting.resume) itemFact(card, "如何恢复", task.waiting.resume);
    }
    if (Array.isArray(task.dependsOn) && task.dependsOn.length) {
      itemFact(card, "前置条件", task.dependsOn.map((dep) => dependencyDetailText(dep)).join("；"));
    }
    content.push(card);
  }
  if (task.detail) {
    const description = el("div", "description markdown");
    renderMarkdown(description, task.detail);
    content.push(description);
  }
  if (!isLongTask() && task.checklist) content.push(collabChecklistSection(task));
  if (!isLongTask()) content.push(roundCompareSection(task));
  if (task.reviewers.length) {
    const reviewers = group("row pills");
    for (const id of task.reviewers) {
      const review = task.events.find((e) => e.type === "review" && e.round === task.round && e.seatId === id);
      const value = review ? review.author + " · " + verdictNames[review.verdict] : seatName(id);
      reviewers.append(chip(value, review?.verdict));
    }
    content.push(reviewers);
  }
  const taskFiles = Array.isArray(task.files) ? task.files : [];
  if (taskFiles.length || canUploadWorkFiles()) {
    const files = group("task-files");
    const taskFilesHead = group("spread task-files-head", el("h3", "", "任务文件"));
    if (canUploadWorkFiles()) taskFilesHead.append(button("上传任务文件", "link", () => openFiles(task.id)));
    files.append(taskFilesHead);
    if (!taskFiles.length) files.append(el("p", "hint", "暂无任务文件。"));
    for (const file of taskFiles) {
      const details = [formatBytes(file.bytes), time(file.updatedAt)];
      if (file.uploadedBy?.name) details.push(file.uploadedBy.name);
      const info = group("grow", el("strong", "", file.name), el("small", "", details.join(" · ")));
      if (file.sha256) {
        const digest = button("SHA-256 " + shortDigest(file.sha256), "link file-digest", () => copy(file.sha256, "文件 SHA-256"));
        digest.title = "SHA-256 " + file.sha256;
        info.append(digest);
      }
      const row = group("row task-file", group("file-icon", icon("doc")), info);
      row.append(button("下载", "secondary small", () => run(null, async () => {
        await downloadWorkFile(file);
        notify("已开始下载 " + file.name);
      })));
      files.append(row);
    }
    content.push(files);
  }
  const old = $("#compose");
  const prior = state.detail;
  const sameTask = prior?.id === task.id && prior.workId === task.workId;
  const existingDraft = sameTask ? $("#detail textarea[aria-label='未发送草稿']") : null;
  const savedDraft = taskDraftFor(task);
  const preservedDraft = sameTask ? (existingDraft?.value || prior?.unsentDraft || "") : (savedDraft?.text || "");
  const editing = Boolean(old && sameTask && (old.dataset.dirty || old.contains(document.activeElement)));
  const samePolicy = editing && prior.round === task.round &&
    ["actions", "statuses", "pendingRequests"].every((key) => prior[key].join() === task[key].join());
  const focus = samePolicy && old.contains(document.activeElement) ? document.activeElement : null;
  if (task.actions.length) {
    const form = samePolicy ? old : composer(task);
    if (editing && !samePolicy) {
      const draft = old.elements;
      if (task.actions.includes(draft.type.value)) {
        form.elements.type.value = draft.type.value;
        form.elements.type.onchange();
        for (const name of ["target", "replyTo", "verdict"]) {
          if (draft[name] && form.elements[name]) {
            form.elements[name].value = name === "verdict" && prior.round !== task.round ? "" : draft[name].value;
          }
        }
      } else {
        // An obsolete draft must never turn into another kind of message implicitly.
        form.elements.type.add(new Option("重新选择操作", "", true, true), 0);
        form.elements.type.onchange();
      }
      form.dataset.dirty = "yes";
      form.elements.text.value = draft.text.value;
      form.querySelector(".error").textContent = "任务已更新，草稿保留。请核对当前轮次、类型和收件人。";
      saveTaskDraft(form, task);
    } else if (!samePolicy && savedDraft) {
      applyTaskDraft(form, task, savedDraft);
    }
    content.push(form);
  } else if (editing && old.elements.text.value) {
    const draftText = old.elements.text.value;
    const draft = el("textarea");
    draft.readOnly = true;
    draft.value = draftText;
    draft.setAttribute("aria-label", "未发送草稿");
    content.push(el("p", "hint", "当前任务已只读，以下草稿未发送。"), draft);
    task.unsentDraft = draftText;
  } else if (preservedDraft) {
    const draft = el("textarea");
    draft.readOnly = true;
    draft.value = preservedDraft;
    draft.setAttribute("aria-label", "未发送草稿");
    content.push(el("p", "hint", "当前任务已只读，以下草稿未发送。"), draft);
    task.unsentDraft = preservedDraft;
  } else if (task.status === "paused") {
    content.push(el("p", "hint", "任务已暂停，等待管理员恢复后才能继续。"));
  } else if (task.status === "closed") {
    content.push(el("p", "hint", "任务已关闭并终止，仅保留查看。"));
  } else if (state.identity.role === "source" && !state.work.archived && !["done", "failed"].includes(task.status)) {
    content.push(el("p", "hint", "当前只读。收到发给你的资料请求后，可以在这里答复。"));
  }
  const requestSummary = task.openRequests
    ? task.openRequests + " 条资料请求待答复"
    : (task.leftoverRequests ? task.leftoverRequests + " 条遗留未答请求（不可回复）" : "最新在前");
  const heading = group("spread timeline-head", el("h3", "", "协作记录 · " + task.eventCount),
    el("span", "muted-small", requestSummary));
  const events = timeline(task);
  if (mobileDetailLayer) {
    content.unshift(button("返回任务列表", "secondary mobile-detail-back", () => closeMobileDetail(), "chevron-left"));
  }
  $("#detail").replaceChildren(...content, heading, events);
  focus?.focus({ preventScroll: true });
}

async function loadOlderEvents() {
  const task = state.detail;
  if (!task?.hasMore || !state.work) return;
  const workId = state.work.id;
  const currentStart = Number.isInteger(task.eventStart) ? task.eventStart : 0;
  const limit = 40;
  const from = Math.max(0, currentStart - limit);
  const { task: older } = await api("tasks", {
    workId, id: task.id, query: { from, limit: Math.max(1, currentStart - from) },
  });
  if (state.detail?.id !== task.id || state.work?.id !== workId) return;
  const known = new Set(task.events.map((event) => event.id));
  const merged = [...(older.events || []).filter((event) => !known.has(event.id)), ...task.events];
  state.detail = {
    ...task,
    events: merged,
    eventStart: Number.isInteger(older.eventStart) ? older.eventStart : from,
    hasMore: Boolean(older.hasMore),
    eventCount: Number.isInteger(older.eventCount) ? older.eventCount : task.eventCount,
  };
  renderDetail(state.detail);
}

let chatMessages = [];
let chatTimer = null;
let mentionState = { open: false, start: 0, end: 0, query: "", items: [], index: 0 };

function seatDisplayName(seat) {
  return seat.label + (seat.member ? " · " + seat.member.name : " · 待认领");
}

function chatMentionSeats() {
  return (state.work?.seats || []).filter((seat) => seat.role !== "human");
}

function closeMentionPopup() {
  mentionState.open = false;
  mentionState.items = [];
  mentionState.index = 0;
  const popup = $("#chat-mention-popup");
  if (popup) { popup.hidden = true; popup.replaceChildren(); }
  const input = $("#chat-input");
  if (input) { input.removeAttribute("aria-expanded"); input.removeAttribute("aria-activedescendant"); }
}

function chooseMention(seat) {
  const input = $("#chat-input");
  if (!input || !mentionState.open) return;
  const inserted = "@" + seat.id + " ";
  const value = input.value;
  input.value = value.slice(0, mentionState.start) + inserted + value.slice(mentionState.end);
  const caret = mentionState.start + inserted.length;
  closeMentionPopup();
  input.focus();
  input.setSelectionRange(caret, caret);
}

function mentionMatches(query) {
  const q = (query || "").trim().toLowerCase();
  const seats = chatMentionSeats();
  if (!q) return seats;
  return seats.filter((seat) => {
    const fields = [seat.id, seat.label, seat.member?.name || "", roles[seat.role] || seat.role];
    return fields.some((value) => value.toLowerCase().includes(q));
  });
}

function renderMentionPopup() {
  const popup = $("#chat-mention-popup");
  const input = $("#chat-input");
  if (!popup || !input) return;
  if (!mentionState.open) { closeMentionPopup(); return; }
  popup.hidden = false;
  popup.replaceChildren();
  input.setAttribute("aria-expanded", "true");
  input.setAttribute("aria-controls", "chat-mention-popup");
  if (!mentionState.items.length) {
    popup.append(el("div", "mention-empty", "没有匹配的席位，可继续输入或删除 @ 后的内容"));
    input.removeAttribute("aria-activedescendant");
    return;
  }
  mentionState.items.forEach((seat, index) => {
    const active = index === mentionState.index;
    const option = button("", "mention-option" + (active ? " active" : ""), () => chooseMention(seat));
    option.type = "button";
    option.setAttribute("role", "option");
    option.id = "chat-mention-option-" + index;
    option.setAttribute("aria-selected", active ? "true" : "false");
    option.append(group("avatar mention-avatar " + seat.role, icon(seat.role)));
    const roleText = roles[seat.role] || seat.role;
    const online = Boolean(seat.member?.presence?.online);
    const title = seat.member ? seat.member.name : seat.label;
    const detailParts = [];
    if (seat.member) {
      if (seat.label !== roleText) detailParts.push(seat.label);
      detailParts.push(roleText, online ? "在线" : "离线");
    } else {
      if (seat.label !== roleText) detailParts.push(seat.label);
      detailParts.push("待认领");
    }
    option.append(group("mention-info", el("strong", "", title), el("span", "muted-small", detailParts.join(" · "))));
    option.append(el("code", "", "@" + seat.id));
    option.addEventListener("mouseenter", () => {
      if (mentionState.index !== index) {
        mentionState.index = index;
        renderMentionPopup();
      }
    });
    popup.append(option);
  });
  const activeOption = popup.querySelector(".mention-option.active");
  if (activeOption) {
    input.setAttribute("aria-activedescendant", activeOption.id);
    activeOption.scrollIntoView({ block: "nearest" });
  }
}

function updateMentionPopup() {
  const input = $("#chat-input");
  const modal = $("#chat-modal");
  const popup = $("#chat-mention-popup");
  if (!input || !popup || !modal?.open) return;
  const position = input.selectionStart ?? input.value.length;
  const before = input.value.slice(0, position);
  const match = /(^|[\s(（,，、;；])@([^\s@]*)$/.exec(before);
  if (!match || match[2].length > 40) {
    if (mentionState.open) closeMentionPopup();
    return;
  }
  const start = before.lastIndexOf("@");
  const items = mentionMatches(match[2]);
  const previousSeat = mentionState.open && mentionState.items[mentionState.index] ? mentionState.items[mentionState.index].id : null;
  mentionState = { open: true, start, end: position, query: match[2], items, index: 0 };
  if (previousSeat) {
    const index = items.findIndex((seat) => seat.id === previousSeat);
    if (index !== -1) mentionState.index = index;
  }
  renderMentionPopup();
}

function renderChatMentions() {
  const work = state.work;
  if (!work) return;
  const picker = $("#chat-mentions");
  const chips = work.seats.filter((seat) => seat.role !== "human").map((seat) => {
    const chip = button("@" + seatDisplayName(seat), "mention-chip " + seat.role, () => {
      const input = $("#chat-input");
      const start = input.selectionStart ?? input.value.length;
      const end = input.selectionEnd ?? input.value.length;
      const inserted = "@" + seat.id + " ";
      input.value = input.value.slice(0, start) + inserted + input.value.slice(end);
      closeMentionPopup();
      input.focus();
      input.selectionStart = input.selectionEnd = start + inserted.length;
    }, seat.role);
    chip.type = "button";
    return chip;
  });
  picker.replaceChildren(...chips);
}

function chatGuidance(longTask) {
  const usage = "输入 @ 选择一位或多位成员，用方向键选择，回车或 Tab 确认。";
  return usage + (longTask
    ? "讨论和确认会保留在聊天里。要变更分工，请在任务清单中指派。AI 通过接口接手和保存进度。"
    : "可向决策席说明分工要求。“安排执行”和“确认执行”仅限人工管理员发送；普通派工已授权，按任务接口直接读详情、报进度并开工，不需要聊天确认；聊天和心跳不会启动 AI 或写入进度。");
}

function renderChatIntent() {
  $(".chat-guide").textContent = chatGuidance(isLongTask());
  const select = $("#chat-intent");
  const previous = select.value || "ask";
  const options = [["ask", "咨询 / 讨论"], ["execute", "安排执行（人工）"], ["approve", "确认执行（人工）"]]
    .filter(([value]) => value === "ask" || isAdmin());
  select.replaceChildren(...options.map(([value, label]) => new Option(label, value)));
  const valid = options.some(([value]) => value === previous);
  select.value = valid ? previous : "ask";
}

function renderChatMessages() {
  const box = $("#chat-messages");
  if (!chatMessages.length) {
    box.replaceChildren(empty("chat", "还没有人工聊天记录", "在下方输入消息并 @ 需要沟通的成员。"));
    return;
  }
  box.replaceChildren(...chatMessages.map((message) => {
    const isHuman = ["human", "admin"].includes(message.author?.role);
    const authorRole = isHuman ? "human" : (message.author?.role || "worker");
    const avatar = group("avatar " + authorRole, icon(authorRole));
    const roleText = isHuman
      ? "人工 · 管理员" : (roles[message.author?.role] || message.author?.role || "");
    const head = group("row chat-head", avatar, el("strong", "", message.author?.name || "未知成员"),
      el("span", "muted-small", roleText));
    const intent = message.intent || "ask";
    head.append(chip(intent === "execute" ? "安排执行" : intent === "approve" ? "确认执行" : "咨询 / 讨论",
      intent === "execute" ? "priority" : intent === "approve" ? "done" : ""));
    const stamp = el("time", "", time(message.createdAt));
    stamp.dateTime = message.createdAt;
    head.append(stamp);
    const item = group("chat-message " + authorRole, head);
    if (message.mentions?.length) {
      item.append(group("chat-mentions-line", ...message.mentions.map((id) => {
        const seat = currentSeat(id);
        return el("span", "mention-tag", "@" + (seat ? seatDisplayName(seat) : id));
      })));
    }
    const body = el("div", "chat-text markdown");
    renderMarkdown(body, message.text || "");
    item.append(body);
    return item;
  }));
  requestAnimationFrame(() => { box.scrollTop = box.scrollHeight; });
}

async function loadChat(scrollToBottom = false) {
  if (!state.identity || !state.work) return;
  const workId = state.work.id;
  try {
    const result = await api("chat", { workId, query: { limit: 100 }, method: "GET" });
    if (state.work?.id !== workId) return;
    const changed = JSON.stringify(result.messages) !== JSON.stringify(chatMessages);
    chatMessages = result.messages || [];
    if (changed || scrollToBottom) renderChatMessages();
    if (scrollToBottom) {
      const box = $("#chat-messages");
      requestAnimationFrame(() => { box.scrollTop = box.scrollHeight; });
    }
  } catch (error) {
    if ($("#chat-modal").open) $("#chat-error").textContent = error.message;
  }
}

function openChat() {
  if (!state.work) return;
  ensureDrafts(state.work.id);
  $("#chat-sub").textContent = state.work.name + " · 人工指挥与咨询";
  $("#chat-error").textContent = "";
  $("#chat-input").value = drafts.chat || "";
  closeMentionPopup();
  chatMessages = [];
  renderChatMentions();
  renderChatIntent();
  renderChatMessages();
  openDialog($("#chat-modal"));
  loadChat(true);
  window.clearInterval(chatTimer);
  chatTimer = window.setInterval(() => {
    if ($("#chat-modal").open && !document.hidden && !state.busy) loadChat();
  }, 3000);
  $("#chat-input").focus();
}

const chatInput = $("#chat-input");
chatInput.addEventListener("input", () => {
  ensureDrafts(state.work?.id);
  drafts.chat = chatInput.value;
  saveDrafts();
  if (!chatComposing) updateMentionPopup();
});
chatInput.addEventListener("compositionstart", () => { chatComposing = true; });
chatInput.addEventListener("compositionend", () => { chatComposing = false; updateMentionPopup(); });
chatInput.addEventListener("click", updateMentionPopup);
chatInput.addEventListener("keyup", (event) => {
  if (!["ArrowUp", "ArrowDown", "Enter", "Tab", "Escape"].includes(event.key)) updateMentionPopup();
});
chatInput.addEventListener("keydown", (event) => {
  if (event.isComposing || event.keyCode === 229) return;
  if (!mentionState.open) return;
  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
    if (!mentionState.items.length) return;
    event.preventDefault();
    const step = event.key === "ArrowDown" ? 1 : -1;
    const length = mentionState.items.length;
    mentionState.index = (mentionState.index + step + length) % length;
    renderMentionPopup();
  } else if (event.key === "Enter" || event.key === "Tab") {
    if (mentionState.items.length) {
      event.preventDefault();
      chooseMention(mentionState.items[mentionState.index]);
    }
  } else if (event.key === "Escape") {
    event.preventDefault();
    closeMentionPopup();
  }
});
chatInput.addEventListener("blur", () => {
  window.setTimeout(() => {
    if (document.activeElement !== chatInput) closeMentionPopup();
  }, 120);
});
$("#chat-mention-popup").addEventListener("mousedown", (event) => event.preventDefault());
$("#human-chat").onclick = openChat;
$("#chat-modal").addEventListener("close", () => {
  window.clearInterval(chatTimer);
  chatTimer = null;
  closeMentionPopup();
});
onSubmit($("#chat-form"), async () => {
  const workId = state.work?.id;
  if (!workId) return;
  const text = $("#chat-input").value.trim();
  if (!text) throw new Error("请先输入聊天内容。");
  const intent = $("#chat-intent").value;
  await api("chat", { workId, body: { text, intent } });
  if (state.work?.id !== workId) return;
  $("#chat-input").value = "";
  if (drafts.workId === workId) {
    drafts.chat = "";
    saveDrafts();
  }
  closeMentionPopup();
  await loadChat(true);
});

async function boot() {
  if (["127.0.0.1", "localhost", "[::1]"].includes(location.hostname)) {
    fetch("/api/info", { cache: "no-store" }).then((r) => r.json()).then(({ addresses, port }) => {
      const host = addresses?.find((a) => a.interfaceName.startsWith("en"));
      if (host) state.origin = "http://" + host.address + ":" + port;
    }).catch(() => {});
  }
  let stored;
  try { stored = JSON.parse(sessionStorage.getItem(storageKey)); } catch { /* No session. */ }
  if (!stored?.token) return leave("", { keepWorkUrl: true });
  try {
    const { identity } = await api("me", { token: stored.token });
    if (identity.role !== "admin") return leave("", { keepWorkUrl: true });
    await enter(stored.token, identity, stored.workId);
  } catch (error) {
    leave(error.message, { keepWorkUrl: true });
  }
}

window.setInterval(() => {
  if (streamConnected) return;
  if (!state.identity || state.busy || state.syncing || document.hidden || document.querySelector("dialog[open]")) return;
  sync({ poll: true }).catch((error) => notify("同步失败 · " + error.message, true));
}, 6000);
window.setInterval(() => {
  if (!state.identity || !state.token || state.busy || state.syncing || document.hidden || document.querySelector("dialog[open]")) return;
  api("heartbeat", { workId: state.work?.id, method: "GET" })
    .then(() => sync({ poll: true }))
    .catch(() => {});
}, 30000);
function syncBoardViewport() {
  const viewport = window.visualViewport;
  const height = Math.round(viewport?.height || window.innerHeight);
  const root = document.documentElement;
  root.style.setProperty("--board-vvh", height + "px");
  root.style.setProperty("--board-vvtop", Math.max(0, Math.round(viewport?.offsetTop || 0)) + "px");
  root.classList.toggle("board-short-viewport", height <= 620);
}
window.visualViewport?.addEventListener("resize", syncBoardViewport);
window.visualViewport?.addEventListener("scroll", syncBoardViewport);
window.addEventListener("resize", syncBoardViewport);
syncBoardViewport();
document.addEventListener("visibilitychange", () => {
  if (document.hidden || !state.identity || state.busy || state.syncing) return;
  if (document.querySelector("dialog[open]")) { pendingStreamSync = true; return; }
  sync({ poll: true }).catch(() => {});
  if ($("#chat-modal").open) loadChat();
});
window.addEventListener("online", () => {
  if (!state.identity || state.busy || state.syncing) return;
  if (document.querySelector("dialog[open]")) { pendingStreamSync = true; return; }
  sync({ poll: true }).catch(() => {});
});
if (history.state?.__boardLayer) {
  try { history.replaceState({ ...history.state, __boardLayer: undefined }, ""); } catch { /* Ignore restricted history. */ }
}
boot();
