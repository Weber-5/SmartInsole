pub use crate::diagnostics::Arrival;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{binding, preview::Preview, serial::protocol};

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
    pub preview: Option<Preview>,
    pub readings: Option<protocol::Summary>,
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
            preview: None,
            readings: None,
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
}

impl Link {
    pub fn live_side(&self) -> Option<protocol::Side> {
        let readings = self.readings.as_ref()?;
        if self.phase != Phase::Subscribed
            || self.subscription.is_none()
            || readings.conflict.is_some()
        {
            return None;
        }
        readings
            .sides
            .iter()
            .find(|r| r.check.receipt.is_some() && r.latest.is_some())
            .map(|r| r.wire_label.foot())
    }
}

impl Overview {
    pub fn both_ready(&self) -> bool {
        let [a, b] = self.links.as_slice() else {
            return false;
        };
        a.device.id != b.device.id
            && a.device.address.value != b.device.address.value
            && a.subscription != b.subscription
            && a.epoch != b.epoch
            && matches!((a.live_side(), b.live_side()), (Some(x),Some(y)) if x != y)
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
    Configure {
        subscription: Uuid,
        request: binding::Request,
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
            Self::InvalidData => "无法完整读取蓝牙通知，请重新连接。",
            Self::Overflow => {
                "通知队列已满，无法保证完整性。已中断该来源，请检查磁盘和系统负载后重连。"
            }
            Self::Stale => "连接或订阅已经变化，请重新核对来源与足侧。",
            Self::Conflict => "设备已连接，请选择另一只鞋垫。",
            Self::Busy => "操作正在进行或已占用两路连接。",
            Self::Folder => "无法打开校准目录。",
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
            serde_json::json!({"type":"preview","subscription":id,"visible":false}),
            serde_json::json!({"type":"unsubscribe","subscription":id}),
            serde_json::json!({"type":"configure","subscription":id,"request":{"ticket":id,"side":"L","action":{"type":"calibrate","kind":"pressure"}}}),
        ] {
            let cmd = serde_json::json!({"type":"operate","epoch":id,"operation":operation});
            assert!(serde_json::from_value::<Command>(cmd).is_ok());
        }
        for removed in ["setSide", "start", "mark", "stop", "verify"] {
            assert!(
                serde_json::from_value::<Operation>(serde_json::json!({
                    "type":removed,"subscription":id,"side":"right","hardware":"","firmware":""
                }))
                .is_err()
            );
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
