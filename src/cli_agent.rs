use anyhow::{anyhow, bail, Context, Result};
use reqwest::redirect::Policy;
use reqwest::{Client, Method};
use serde_json::{json, Value};
use std::io::IsTerminal;
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;
use url::Url;

const HELP: &str = "用法：lan-file-share agent --profile <独立文件> <命令> [参数]
命令：join <服务根地址> [--start] | me | heartbeat | doc [taskId] | tasks | task <id> | create | update |
      chat [limit] | chat-send | files [--task <任务ID>] | upload <本地路径> [远端文件名] [--task <任务ID>] |
      download <文件名> <保存路径>
      next | action（stdin JSON） |
      relay status|handoff <任务ID> | relay take <任务ID> [--verify ok|failed] [--note 说明] | relay checkpoint <任务ID>（stdin JSON） |
      relay drop <任务ID> [--reason quota|handoff|blocked] [--next 席位] [--note 说明] |
      relay wrapup <任务ID> [--note 说明] | relay force <任务ID> [--to 席位] [--note 说明]
create/update/chat-send/checkpoint/action 从 stdin 读取 JSON。join 使用 AGENT_INVITE、AGENT_SEAT、AGENT_NAME 或交互输入。
接力任务使用 next 查看当前项，action 提交模板中的 body。旧 relay 写操作只用于兼容清单建立前的旧客户端。heartbeat 不保存进度。";

fn timeout(env_name: &str, fallback_ms: u64) -> Duration {
    let value = std::env::var(env_name)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(fallback_ms);
    Duration::from_millis(value)
}

fn make_client() -> Result<Client> {
    Client::builder()
        .redirect(Policy::none())
        .build()
        .map_err(|e| anyhow!(e))
}

fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

async fn read_stdin_text() -> Result<String> {
    let mut input = String::new();
    tokio::io::stdin().read_to_string(&mut input).await?;
    Ok(input)
}

async fn prompt_line(prompt: &str, hidden: bool) -> Result<String> {
    if !std::io::stdin().is_terminal() {
        let input = read_stdin_text().await?;
        return Ok(input.split(['\r', '\n']).next().unwrap_or("").to_string());
    }
    let _ = hidden;
    print!("{prompt}");
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::stdin().lock(), &mut line)?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

fn reject_work_id(value: &Value) -> Result<()> {
    match value {
        Value::Object(map) => {
            if map.contains_key("workId") {
                bail!("请求不能指定 workId");
            }
            for child in map.values() {
                reject_work_id(child)?;
            }
        }
        Value::Array(items) => {
            for child in items {
                reject_work_id(child)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn parse_error_detail(text: &str) -> String {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|value| {
            value
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .filter(|message| !message.is_empty())
        .map(|message| format!("：{message}"))
        .unwrap_or_default()
}

async fn post_json_quiet(client: &Client, url: &str, body: &Value) -> Result<Value> {
    let response = client
        .post(url)
        .json(body)
        .timeout(timeout("AGENT_CLIENT_TIMEOUT_MS", 300_000))
        .send()
        .await
        .context("请求失败")?;
    let status = response.status();
    if !status.is_success() {
        bail!("服务返回状态 {}", status.as_u16());
    }
    response
        .json::<Value>()
        .await
        .map_err(|_| anyhow!("服务响应格式无效"))
}

async fn join(raw_url: &str, profile: &str, start: bool) -> Result<()> {
    let parsed = Url::parse(raw_url).map_err(|_| anyhow!("服务地址无效"))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !matches!(parsed.path(), "" | "/")
    {
        bail!("服务地址无效");
    }
    let base = parsed.origin().ascii_serialization();
    if tokio::fs::try_exists(profile).await.unwrap_or(false) {
        bail!("profile 已存在，拒绝覆盖");
    }
    let interactive = std::io::stdin().is_terminal();
    let env_seat = std::env::var("AGENT_SEAT").ok().filter(|v| !v.is_empty());
    let env_name = std::env::var("AGENT_NAME").ok().filter(|v| !v.is_empty());
    if !interactive && (env_seat.is_none() || env_name.is_none()) {
        bail!("非交互模式必须设置 AGENT_SEAT 和 AGENT_NAME");
    }
    let invite = match std::env::var("AGENT_INVITE").ok().filter(|v| !v.is_empty()) {
        Some(value) => value,
        None => prompt_line("一次性邀请码：", true).await?,
    };
    if invite.is_empty() {
        bail!("邀请码不能为空");
    }
    let client = make_client()?;
    let preview = post_json_quiet(
        &client,
        &format!("{base}/api/agent/invitations/preview"),
        &json!({ "invite": invite }),
    )
    .await?;
    println!("{}", serde_json::to_string_pretty(&preview)?);
    let mut seat_id = env_seat;
    let mut name = env_name;
    if seat_id.is_none() {
        seat_id = Some(prompt_line("seatId：", false).await?);
    }
    if name.is_none() {
        name = Some(prompt_line("name：", false).await?);
    }
    let seat_id = seat_id.unwrap_or_default();
    let name = name.unwrap_or_default();
    if seat_id.is_empty() || name.is_empty() {
        bail!("必须提供 seatId 和 name");
    }
    if interactive {
        let work_name = preview
            .get("work")
            .and_then(|w| w.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let confirm = prompt_line(
            &format!("确认永久绑定身份至 {work_name}？输入 yes："),
            false,
        )
        .await?;
        if confirm != "yes" {
            bail!("未确认");
        }
    }
    // Exclusively create the profile file (0600) before claiming.
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        options.mode(0o600);
    }
    let mut lock = match options.open(profile).await {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            bail!("profile 已存在或正在使用")
        }
        Err(_) => bail!("无法创建 profile"),
    };
    let mut body = json!({ "invite": invite, "seatId": seat_id, "name": name });
    if start {
        body["start"] = json!(true);
    }
    let result = post_json_quiet(&client, &format!("{base}/api/agent/claim"), &body).await;
    match result {
        Ok(claimed) => {
            let saved = json!({
                "base": base,
                "token": claimed.get("token").cloned().unwrap_or(Value::Null),
                "identity": claimed.get("identity").cloned().unwrap_or(Value::Null),
            });
            let mut text = serde_json::to_string_pretty(&saved)?;
            text.push('\n');
            lock.write_all(text.as_bytes()).await?;
            lock.sync_all().await?;
            drop(lock);
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "identity": claimed.get("identity"),
                    "work": claimed.get("work"),
                    "started": claimed.get("started"),
                    "next": claimed.get("next"),
                }))?
            );
            Ok(())
        }
        Err(error) => {
            drop(lock);
            let _ = tokio::fs::remove_file(profile).await;
            Err(error)
        }
    }
}

async fn run_command(profile: &str, command: &str, rest: &[String]) -> Result<()> {
    let raw = tokio::fs::read_to_string(profile)
        .await
        .map_err(|_| anyhow!("无法读取 profile"))?;
    let data: Value = serde_json::from_str(&raw).map_err(|_| anyhow!("profile 无效"))?;
    let token = data
        .get("token")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow!("profile 无效"))?
        .to_string();
    let base = data
        .get("base")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow!("profile 无效"))?
        .trim_end_matches('/')
        .to_string();
    let work_id = data
        .get("identity")
        .and_then(|v| v.get("workId"))
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow!("profile 无效"))?
        .to_string();
    let _ = work_id;
    let client = make_client()?;
    let json_timeout = timeout("AGENT_CLIENT_TIMEOUT_MS", 300_000);
    let file_timeout = timeout("AGENT_CLIENT_TIMEOUT_MS", 30 * 60 * 1000);

    let take_task_flag = |values: &[String]| -> Result<(Option<String>, Vec<String>)> {
        if let Some(index) = values.iter().position(|value| value == "--task") {
            let Some(task_id) = values.get(index + 1).cloned() else {
                bail!("--task 需要任务 ID");
            };
            let mut filtered = values.to_vec();
            filtered.drain(index..=index + 1);
            Ok((Some(task_id), filtered))
        } else {
            Ok((None, values.to_vec()))
        }
    };

    if command == "download" {
        if rest.len() < 2 {
            bail!("download 需要文件名和保存路径");
        }
        let url = format!(
            "{base}/api/agent/files/download?name={}",
            crate::state::percent_encode_component(&rest[0])
        );
        let response = client
            .get(url)
            .header("Authorization", bearer(&token))
            .timeout(file_timeout)
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            bail!(
                "服务返回状态 {}{}",
                status.as_u16(),
                parse_error_detail(&text)
            );
        }
        let mut response = response;
        let mut file = tokio::fs::File::create(&rest[1]).await?;
        let mut bytes = 0u64;
        while let Some(chunk) = response.chunk().await? {
            bytes += chunk.len() as u64;
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        println!("{}", json!({ "saved": rest[1], "bytes": bytes }));
        return Ok(());
    }

    let mut method = Method::GET;
    let mut path: String;
    let mut json_body: Option<Value> = None;
    let mut upload_file: Option<String> = None;

    if command == "me" {
        path = "/api/agent/me".into();
    } else if command == "heartbeat" {
        path = "/api/agent/heartbeat".into();
    } else if command == "doc" {
        path = "/agent/doc".into();
        if let Some(task_id) = rest.first() {
            path.push_str(&format!(
                "?taskId={}",
                crate::state::percent_encode_component(task_id)
            ));
        }
    } else if command == "tasks" {
        path = "/api/agent/tasks".into();
    } else if command == "task" && !rest.is_empty() {
        path = format!(
            "/api/agent/tasks?id={}",
            crate::state::percent_encode_component(&rest[0])
        );
    } else if command == "files" {
        let (task_id, values) = take_task_flag(rest)?;
        if !values.is_empty() {
            bail!("files 参数无效");
        }
        path = "/api/agent/files".into();
        if let Some(task_id) = task_id {
            path.push_str(&format!(
                "?taskId={}",
                crate::state::percent_encode_component(&task_id)
            ));
        }
    } else if command == "upload" {
        let (task_id, values) = take_task_flag(rest)?;
        let Some(local_path) = values.first() else {
            bail!("upload 需要本地文件路径");
        };
        let remote_name = values.get(1).cloned().unwrap_or_else(|| {
            Path::new(local_path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| local_path.clone())
        });
        let metadata = tokio::fs::metadata(local_path)
            .await
            .map_err(|_| anyhow!("本地文件不存在或无法读取"))?;
        if !metadata.is_file() {
            bail!("upload 需要本地文件路径");
        }
        method = Method::PUT;
        path = format!(
            "/api/agent/files?name={}",
            crate::state::percent_encode_component(&remote_name)
        );
        if let Some(task_id) = task_id {
            path.push_str(&format!(
                "&taskId={}",
                crate::state::percent_encode_component(&task_id)
            ));
        }
        upload_file = Some(local_path.clone());
    } else if command == "chat" {
        path = "/api/agent/chat".into();
        if let Some(limit) = rest.first() {
            path.push_str(&format!(
                "?limit={}",
                crate::state::percent_encode_component(limit)
            ));
        }
    } else if command == "next" {
        if !rest.is_empty() {
            bail!("next 不接受参数");
        }
        path = "/api/agent/next".into();
    } else if command == "action" {
        if !rest.is_empty() {
            bail!("action 从 stdin 读取 JSON，不接受参数");
        }
        let input = read_stdin_text().await?;
        let value: Value =
            serde_json::from_str(&input).map_err(|_| anyhow!("stdin 必须是有效 JSON"))?;
        method = Method::POST;
        reject_work_id(&value)?;
        path = "/api/agent/action".into();
        json_body = Some(value);
    } else if command == "relay" {
        let sub = rest.first().map(String::as_str).unwrap_or("");
        let task_id = rest.get(1).cloned().unwrap_or_default();
        if task_id.is_empty() {
            bail!("relay 需要任务 ID");
        }
        let mut flags: std::collections::HashMap<&str, String> = std::collections::HashMap::new();
        let mut index = 2;
        while index < rest.len() {
            let key = rest[index].as_str();
            if !key.starts_with("--") {
                bail!("relay 参数无效");
            }
            let Some(value) = rest.get(index + 1).cloned() else {
                bail!("{key} 需要值");
            };
            flags.insert(key, value);
            index += 2;
        }
        let encoded = crate::state::percent_encode_component(&task_id);
        match sub {
            "status" => path = format!("/api/agent/tasks/relay?id={encoded}"),
            "handoff" => path = format!("/api/agent/tasks/handoff?id={encoded}"),
            "on" | "off" | "take" | "checkpoint" | "drop" | "wrapup" | "force" => {
                method = Method::POST;
                path = "/api/agent/tasks/relay".into();
                let action = match sub {
                    "on" => "enable",
                    "off" => "disable",
                    other => other,
                };
                let mut body = json!({ "id": task_id, "action": action });
                for (flag, key) in [
                    ("--window", "windowMinutes"),
                    ("--interval", "checkpointIntervalMin"),
                    ("--lease", "leaseMinutes"),
                ] {
                    if let Some(raw) = flags.get(flag) {
                        let value: i64 = raw.parse().map_err(|_| anyhow!("{flag} 需要整数"))?;
                        body[key] = json!(value);
                    }
                }
                for (flag, key) in [
                    ("--verify", "verify"),
                    ("--note", "note"),
                    ("--reason", "reason"),
                    ("--next", "nextSeat"),
                    ("--to", "toSeat"),
                ] {
                    if let Some(value) = flags.get(flag) {
                        body[key] = json!(value);
                    }
                }
                if sub == "checkpoint" {
                    let input = read_stdin_text().await?;
                    let value: Value = serde_json::from_str(&input)
                        .map_err(|_| anyhow!("stdin 必须是有效 JSON"))?;
                    reject_work_id(&value)?;
                    body["append"] = value;
                }
                json_body = Some(body);
            }
            _ => bail!("未知 relay 子命令"),
        }
    } else if command == "create" || command == "update" || command == "chat-send" {
        let input = read_stdin_text().await?;
        let value: Value =
            serde_json::from_str(&input).map_err(|_| anyhow!("stdin 必须是有效 JSON"))?;
        reject_work_id(&value)?;
        method = Method::POST;
        path = if command == "create" {
            "/api/agent/tasks".into()
        } else if command == "update" {
            "/api/agent/tasks/update".into()
        } else {
            "/api/agent/chat".into()
        };
        json_body = Some(value);
    } else {
        bail!("未知命令或参数");
    }

    let url = format!("{base}{path}");
    let mut request = client
        .request(method.clone(), url)
        .header("Authorization", bearer(&token));
    if let Some(file_path) = &upload_file {
        let file = tokio::fs::File::open(file_path).await?;
        request = request
            .header("Content-Type", "application/octet-stream")
            .body(reqwest::Body::wrap_stream(ReaderStream::new(file)))
            .timeout(file_timeout);
    } else if let Some(body) = &json_body {
        request = request
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .timeout(json_timeout);
    } else {
        request = request.timeout(json_timeout);
    }
    let response = request.send().await.map_err(|error| {
        if error.is_timeout() {
            anyhow!("请求超时")
        } else {
            anyhow!(error)
        }
    })?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!(
            "服务返回状态 {}{}",
            status.as_u16(),
            parse_error_detail(&text)
        );
    }
    println!("{text}");
    Ok(())
}

pub async fn run(profile: Option<String>, args: Vec<String>) -> Result<()> {
    if args
        .first()
        .map(|value| value == "--help" || value == "-h")
        .unwrap_or(false)
    {
        println!("{HELP}");
        return Ok(());
    }
    let Some(profile) = profile else {
        bail!("必须显式指定 --profile <独立文件>");
    };
    let Some(command) = args.first().cloned() else {
        bail!("缺少命令；使用 --help 查看用法");
    };
    let rest = &args[1..];
    if command == "join" {
        let start = match rest {
            [_] => false,
            [_, flag] if flag == "--start" => true,
            _ => bail!("join 需要服务根地址，可选 --start 用于首次认领并开始接力任务"),
        };
        return join(&rest[0], &profile, start).await;
    }
    run_command(&profile, &command, rest).await
}
