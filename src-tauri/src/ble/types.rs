pub use crate::diagnostics::Arrival;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{binding, preview::Preview, serial::protocol};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub fn foot(self) -> protocol::Side {
        match self {
            Self::Left => protocol::Side::L,
            Self::Right => protocol::Side::R,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Notify,
    Indicate,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Feature {
    pub id: Uuid,
    pub service: Uuid,
    pub characteristic: Uuid,
    pub handle: u16,
    pub mode: Mode,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Address {
    pub value: u64,
    pub random: Option<bool>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    #[serde(skip)]
    pub address: Address,
    pub id: Uuid,
    pub name: String,
    pub suffix: String,
    pub rssi: i16,
    pub hint: bool,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ScanPhase {
    #[default]
    Idle,
    Starting,
    Scanning,
    Cancelling,
    Cancelled,
    Complete,
    Failed,
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Scan {
    pub id: Option<Uuid>,
    pub phase: ScanPhase,
    pub devices: Vec<Device>,
    pub problem: Option<String>,
    pub limited: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    Connecting,
    Discovering,
    Ready,
    Subscribing,
    Subscribed,
    Unsubscribing,
    Closing,
    Disconnected,
    Failed,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Recording {
    pub id: Uuid,
    pub step: u8,
    pub notifications: String,
    pub bytes: String,
    pub segment_has_bytes: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    pub id: Uuid,
    pub side: Side,
    pub source: Uuid,
    pub epoch: Uuid,
    pub file: String,
    pub notifications: String,
    pub bytes: String,
    pub marks: u8,
    pub complete: bool,
    pub verified: bool,
    pub detail: &'static str,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    pub device: Device,
    pub epoch: Uuid,
    pub phase: Phase,
    pub features: Vec<Feature>,
    pub services: usize,
    pub skipped: usize,
    pub selected: Option<Uuid>,
    pub subscription: Option<Uuid>,
    pub side: Option<Side>,
    pub preview: Option<Preview>,
    pub readings: Option<protocol::Summary>,
    pub recording: Option<Recording>,
    pub saving: bool,
    pub problem: Option<&'static str>,
}

impl Link {
    pub fn new(device: Device, epoch: Uuid) -> Self {
        Self {
            device,
            epoch,
            phase: Phase::Connecting,
            features: vec![],
            services: 0,
            skipped: 0,
            selected: None,
            subscription: None,
            side: None,
            preview: None,
            readings: None,
            recording: None,
            saving: false,
            problem: None,
        }
    }
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub scan: Scan,
    pub dual_ready: bool,
    pub links: Vec<Link>,
    pub recent: Vec<Receipt>,
    pub directory: String,
    pub close_blocked: bool,
}

impl Overview {
    pub fn both_verified(&self) -> bool {
        let [a, b] = self.links.as_slice() else {
            return false;
        };
        let verified = |l: &Link| {
            l.phase == Phase::Subscribed
                && l.subscription.is_some()
                && l.side.is_some_and(|side| {
                    l.readings.as_ref().is_some_and(|s| {
                        let r = &s.sides[side.foot().index()];
                        s.conflict.is_none() && r.check.verified && r.latest.is_some()
                    })
                })
        };
        a.device.id != b.device.id
            && a.device.address.value != b.device.address.value
            && a.subscription != b.subscription
            && a.epoch != b.epoch
            && a.side != b.side
            && verified(a)
            && verified(b)
    }
}

#[derive(Debug, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Command {
    Scan,
    CancelScan { scan_id: Uuid },
    Connect { device_id: Uuid },
    Disconnect { epoch: Uuid },
    DisconnectAll,
    Operate { epoch: Uuid, operation: Operation },
    ShowDirectory,
}

#[derive(Debug, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Operation {
    Subscribe {
        feature_id: Uuid,
    },
    Unsubscribe {
        subscription: Uuid,
    },
    Preview {
        subscription: Uuid,
        visible: bool,
    },
    SetSide {
        subscription: Uuid,
        side: Option<Side>,
    },
    Verify {
        subscription: Uuid,
        request: binding::Request,
    },
    Start {
        subscription: Uuid,
        side: Side,
        hardware: String,
        firmware: String,
    },
    Mark {
        sample_id: Uuid,
        step: u8,
    },
    Stop {
        sample_id: Uuid,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Radio,
    Scan,
    ScanStage(&'static str, i32),
    Access,
    Missing,
    Timeout,
    Discovery,
    Disconnected,
    Subscribe,
    Unsubscribe,
    InvalidData,
    Overflow,
    Stale,
    Conflict,
    Busy,
    NoNotifications,
    BadMarker,
    Metadata,
    Storage,
    Verify,
    Folder,
    Binding(&'static str),
}

pub type Result<T> = std::result::Result<T, Fault>;

impl Fault {
    pub fn message(self) -> &'static str {
        match self {
            Self::Binding(message) => message,
            Self::Radio => "未检测到可用的低功耗蓝牙。请在 Windows 打开蓝牙并检查适配器和驱动。",
            Self::Scan | Self::ScanStage(..) => {
                "蓝牙扫描中断。请检查蓝牙开关及应用权限，再重新扫描。"
            }
            Self::Access => "Windows 拒绝访问。请检查蓝牙权限、设备配对要求和其他程序的占用。",
            Self::Missing => "未找到这个连接对象。请确认鞋垫供电并重新扫描。",
            Self::Timeout => "蓝牙操作超时。请靠近鞋垫，确认没有其他设备占用后重连。",
            Self::Discovery => "无法发现服务。请检查设备是否允许 BLE 直连，断开其他连接后重试。",
            Self::Disconnected => "蓝牙连接已中断。请检查鞋垫供电，重连后重新选择特征并核对足侧。",
            Self::Subscribe => "订阅失败。请核对通知或指示特征、配对状态和访问权限后重试。",
            Self::Unsubscribe => "设备未确认取消订阅，已关闭本地连接。请重连后再试。",
            Self::InvalidData => "无法完整读取蓝牙通知。请重新连接，当前片段不可作为完整留样。",
            Self::Overflow => {
                "通知队列已满，无法保证完整性。已中断该来源，请检查磁盘和系统负载后重连。"
            }
            Self::Stale => "连接或订阅已经变化，请重新核对来源与足侧。",
            Self::Conflict => "该足侧或设备已被占用。请确认是两只不同鞋垫，再调整待核验足侧。",
            Self::Busy => "操作正在进行，或已占用两路连接。请先停止留样或断开不用的设备。",
            Self::NoNotifications => "尚无近期非空通知。请检查特征、鞋垫供电与配对，再开始留样。",
            Self::BadMarker => "标记顺序已更新。请核对当前实物点位和操作，等待这一段收到通知。",
            Self::Metadata => {
                "版本只填简短型号或版本号，最长 32 字。请勿填写地址、路径或个人资料。"
            }
            Self::Storage => "留样写入失败。请检查本地目录权限和可用空间，保留已有片段并重新留样。",
            Self::Verify => "留样回读校验失败。请保留本地文件，检查磁盘后重新留样。",
            Self::Folder => "无法打开留样目录。请复制下方位置，在文件资源管理器中查看。",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_require_opaque_tokens_and_do_not_accept_paths_or_hardware_addresses() {
        let id = Uuid::new_v4();
        for operation in [
            serde_json::json!({"type":"subscribe","featureId":id}),
            serde_json::json!({"type":"setSide","subscription":id,"side":"right"}),
            serde_json::json!({"type":"start","subscription":id,"side":"right","hardware":"","firmware":""}),
            serde_json::json!({"type":"mark","sampleId":id,"step":1}),
            serde_json::json!({"type":"stop","sampleId":id}),
        ] {
            let cmd = serde_json::json!({"type":"operate","epoch":id,"operation":operation});
            assert!(serde_json::from_value::<Command>(cmd).is_ok());
        }
        for cmd in [
            serde_json::json!({"type":"connect","deviceId":id,"address":1}),
            serde_json::json!({"type":"operate","epoch":id,"operation":{
                "type":"start","subscription":id,"side":"right","hardware":"","firmware":"","path":"other"
            }}),
        ] {
            assert!(serde_json::from_value::<Command>(cmd).is_err());
        }
    }
}
