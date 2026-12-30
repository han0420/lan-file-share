use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const ROLES: &[(&str, &str)] = &[
    ("decision", "决策"),
    ("reviewer", "评审"),
    ("worker", "执行"),
    ("source", "资料员"),
    ("admin", "管理员"),
    ("human", "人工"),
];

pub fn role_label(role: &str) -> &str {
    ROLES
        .iter()
        .find(|(key, _)| *key == role)
        .map(|(_, label)| *label)
        .unwrap_or(role)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Member {
    pub id: String,
    pub name: String,
    pub role: String,
    #[serde(rename = "seatId")]
    pub seat_id: String,
    #[serde(rename = "claimedAt")]
    pub claimed_at: String,
    #[serde(rename = "tokenHash", default)]
    pub token_hash: String,
    #[serde(rename = "workId", default, skip_serializing_if = "Option::is_none")]
    pub work_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Seat {
    pub id: String,
    pub role: String,
    pub label: String,
    pub member: Option<Member>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkRelaySettings {
    pub default_on: bool,
    pub window_minutes: i64,
    pub checkpoint_interval_min: i64,
    pub lease_minutes: i64,
}

impl Default for WorkRelaySettings {
    fn default() -> Self {
        Self {
            default_on: false,
            window_minutes: 300,
            checkpoint_interval_min: 10,
            lease_minutes: 30,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Work {
    pub id: String,
    pub name: String,
    pub brief: String,
    pub archived: bool,
    pub brief_updated_at: Option<String>,
    pub brief_updated_by: Option<Value>,
    pub relay: WorkRelaySettings,
    pub mode: String,
    pub long_task_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub seats: Vec<Seat>,
}

pub const MODE_COLLAB: &str = "collab";
pub const MODE_LONG_TASK: &str = "long_task";

impl Work {
    pub fn is_long_task(&self) -> bool {
        self.mode == MODE_LONG_TASK
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub work_id: String,
    pub title: String,
    pub detail: String,
    pub priority: String,
    pub owner: String,
    pub reviewers: Vec<String>,
    pub requester: String,
    pub requester_id: String,
    pub status: String,
    pub round: i64,
    pub paused_from: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub event_count: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskDependency {
    pub work_id: String,
    pub task_id: String,
    pub depends_on_task_id: String,
    pub require_round: Option<i64>,
    pub condition: String,
    pub position: i64,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Event {
    pub id: String,
    #[serde(rename = "memberId")]
    pub member_id: String,
    pub author: String,
    pub role: String,
    #[serde(rename = "seatId")]
    pub seat_id: String,
    pub round: i64,
    #[serde(rename = "type")]
    pub kind: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verdict: Option<String>,
    #[serde(rename = "from", skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(rename = "to", skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(rename = "replyTo", skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
    #[serde(rename = "createdAt")]
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Actor {
    pub id: String,
    pub name: String,
    pub role: String,
    #[serde(rename = "seatId")]
    pub seat_id: String,
}

impl Actor {
    pub fn admin() -> Self {
        Self {
            id: "admin".into(),
            name: "管理员".into(),
            role: "admin".into(),
            seat_id: "admin".into(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct WorkFile {
    pub work_id: String,
    pub name: String,
    pub sha256: String,
    pub bytes: i64,
    pub task_id: Option<String>,
    pub uploaded_at: String,
    pub uploaded_by: Option<Value>,
    pub source_name: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    #[serde(rename = "workId")]
    pub work_id: String,
    pub seq: i64,
    pub author: Actor,
    pub text: String,
    pub mentions: Vec<String>,
    pub intent: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
}

#[derive(Clone, Debug)]
pub struct Invitation {
    pub hash: String,
    pub work_id: String,
    pub seat_id: Option<String>,
    pub expires_at: String,
}

pub fn public_member(member: &Member) -> Value {
    let mut value = serde_json::json!({
        "id": member.id,
        "name": member.name,
        "role": member.role,
        "seatId": member.seat_id,
        "claimedAt": member.claimed_at,
    });
    if let (Some(work_id), Some(obj)) = (&member.work_id, value.as_object_mut()) {
        obj.insert("workId".into(), Value::String(work_id.clone()));
    }
    value
}

pub fn actor_from_member(member: &Member) -> Actor {
    Actor {
        id: member.id.clone(),
        name: member.name.clone(),
        role: member.role.clone(),
        seat_id: member.seat_id.clone(),
    }
}
