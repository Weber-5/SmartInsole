use std::io;

use serde::{Deserialize, Serialize};
use tokio_serial::{
    DataBits, ErrorKind, FlowControl, Parity, SerialPort, SerialPortBuilderExt, SerialPortType,
    SerialStream, StopBits,
};

use super::Fault;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Port {
    pub name: String,
    pub description: String,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    pub baud_rate: u32,
    pub data_bits: DataBits,
    pub parity: Parity,
    pub stop_bits: StopBits,
    pub flow_control: FlowControl,
}

impl Config {
    pub(super) fn validate(self) -> Result<(), Fault> {
        if !self.supported() {
            return Err(Fault::Config);
        }
        Ok(())
    }

    pub(crate) fn supported(self) -> bool {
        self.baud_rate != 0
            && !(self.data_bits == DataBits::Five && self.stop_bits == StopBits::Two)
    }

    fn read_back(port: &SerialStream) -> tokio_serial::Result<Self> {
        Ok(Self {
            baud_rate: port.baud_rate()?,
            data_bits: port.data_bits()?,
            parity: port.parity()?,
            stop_bits: port.stop_bits()?,
            flow_control: port.flow_control()?,
        })
    }
}

// serialport reports some Windows Bluetooth virtual ports as Unknown.
#[cfg(windows)]
fn bluetooth_ports() -> Vec<String> {
    use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE, types::FromRegValue};
    let Ok(map) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(r"HARDWARE\DEVICEMAP\SERIALCOMM")
    else {
        return Vec::new();
    };
    map.enum_values()
        .filter_map(Result::ok)
        .filter(|(name, _)| name.to_ascii_lowercase().starts_with(r"\device\bthmodem"))
        .filter_map(|(_, value)| String::from_reg_value(&value).ok())
        .collect()
}

fn number(name: &str) -> Option<u32> {
    let digits = name.strip_prefix("COM")?;
    if digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

pub fn enumerate() -> Result<Vec<Port>, Fault> {
    #[cfg(windows)]
    let bluetooth = bluetooth_ports();
    #[cfg(not(windows))]
    let bluetooth: Vec<String> = Vec::new();
    let mut ports: Vec<_> = tokio_serial::available_ports()
        .map_err(|_| Fault::Enumerate)?
        .into_iter()
        .filter(|p| number(&p.port_name).is_some())
        .map(|p| {
            let description = match p.port_type {
                SerialPortType::UsbPort(usb) => {
                    let product = usb
                        .product
                        .or(usb.manufacturer)
                        .unwrap_or_else(|| "USB 串口".into());
                    format!("{product} · USB {:04X}:{:04X}", usb.vid, usb.pid)
                }
                SerialPortType::BluetoothPort => "蓝牙串口".into(),
                SerialPortType::PciPort => "PCI 串口".into(),
                SerialPortType::Unknown if bluetooth.contains(&p.port_name) => "蓝牙串口".into(),
                SerialPortType::Unknown => "系统串口 · 类型未知".into(),
            };
            Port {
                name: p.port_name,
                description,
            }
        })
        .collect();
    ports.sort_by_key(|p| number(&p.name));
    ports.dedup_by(|a, b| a.name == b.name);
    Ok(ports)
}

pub fn check_target(port: &Port, current: &[Port]) -> Result<(), Fault> {
    if number(&port.name).is_none() || !current.contains(port) {
        return Err(Fault::Missing);
    }
    Ok(())
}

pub fn open(port: Port, config: Config) -> Result<(SerialStream, Config), Fault> {
    config.validate()?;
    check_target(&port, &enumerate()?)?;
    let stream = tokio_serial::new(&port.name, config.baud_rate)
        .data_bits(config.data_bits)
        .parity(config.parity)
        .stop_bits(config.stop_bits)
        .flow_control(config.flow_control)
        .open_native_async()
        .map_err(|error| {
            if enumerate().is_ok_and(|ports| !ports.contains(&port)) {
                Fault::Missing
            } else {
                open_failure(error.kind())
            }
        })?;
    let actual = Config::read_back(&stream).map_err(|_| Fault::ReadBack)?;
    Ok((stream, actual))
}

fn open_failure(error: ErrorKind) -> Fault {
    match error {
        ErrorKind::NoDevice
        | ErrorKind::Io(io::ErrorKind::PermissionDenied | io::ErrorKind::ResourceBusy) => {
            Fault::Busy
        }
        ErrorKind::Io(io::ErrorKind::NotFound) => Fault::Missing,
        ErrorKind::InvalidInput | ErrorKind::Io(io::ErrorKind::InvalidInput) => Fault::Config,
        _ => Fault::Open,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_rechecked_windows_ports_can_open() {
        let port = Port {
            name: "COM16".into(),
            description: "USB".into(),
        };
        let list = std::slice::from_ref(&port);
        assert_eq!(check_target(&port, list), Ok(()));
        assert_eq!(check_target(&port, &[]), Err(Fault::Missing));
        let other = Port {
            description: "PCI".into(),
            ..port.clone()
        };
        assert_eq!(check_target(&other, list), Err(Fault::Missing));
        for path in ["COM0", "COM+1", "COM1/..", "LPT1", "COM1\0", "COM", "COM01"] {
            assert_eq!(number(path), None);
        }
    }

    #[test]
    fn errors_distinguish_busy_unplugged_and_rejected_config() {
        assert_eq!(open_failure(ErrorKind::NoDevice), Fault::Busy);
        assert_eq!(
            open_failure(ErrorKind::Io(io::ErrorKind::PermissionDenied)),
            Fault::Busy
        );
        assert_eq!(
            open_failure(ErrorKind::Io(io::ErrorKind::NotFound)),
            Fault::Missing
        );
        assert_eq!(open_failure(ErrorKind::InvalidInput), Fault::Config);
    }
}
