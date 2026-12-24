//! The device list in formats that other systems can load.

use std::collections::{BTreeMap, BTreeSet};

use axum::extract::State;
use axum::http::header;
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::ApiState;
use super::devices::DeviceFilter;
use super::error::{ApiError, ErrorBody, Query};
use crate::model::{Credentials, Password};

/// Works wherever any credentials do.
const ANY: &str = "admin";
const NETWORK_CLI: &str = "ansible.netcommon.network_cli";

#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Csv,
    Json,
    Ansible,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ExportRequest {
    #[param(inline)]
    format: Format,
}

/// One device, with everything needed to log in and to check the results.
#[derive(Debug, Serialize, ToSchema)]
pub struct ExportedDevice {
    id: u32,
    hostname: String,
    address: String,
    port: u16,
    /// If the device accepts any credentials, these are examples.
    username: String,
    password: String,
    vendor: String,
    os: String,
    profile: String,
    /// What Ansible calls the platform, if the profile says so.
    ansible_network_os: Option<String>,
    enabled: bool,
    tags: BTreeSet<String>,
    /// Generated values, such as the serial number.
    generated: BTreeMap<String, String>,
}

/// Export the devices that match, for the system under test.
///
/// CSV has one more column for each generated value, such as
/// `generated_serial`. The Ansible inventory has a group for each profile and,
/// with the prefix `tag_`, for each tag. It sets the platform and connection
/// type of devices whose profile has `ansible_network_os`.
#[utoipa::path(get, operation_id = "export_devices", path = "/devices/export", tag = "devices",
    params(ExportRequest, DeviceFilter),
    responses(
        (status = 200, content(
            (Vec<ExportedDevice> = "application/json"),
            (String = "text/csv"),
            (String = "application/yaml"))),
        (status = 400, body = ErrorBody)))]
pub async fn devices(
    State(state): State<ApiState>,
    Query(request): Query<ExportRequest>,
    Query(filter): Query<DeviceFilter>,
) -> Result<impl IntoResponse, ApiError> {
    let devices: Vec<ExportedDevice> = filter
        .apply(&state)
        .iter()
        .map(|entry| {
            let record = &entry.record;
            let device = entry.device();
            let profile = device.profile();
            let (username, password) = match &record.credentials {
                Credentials::Keyword(_) => (ANY.to_owned(), ANY.to_owned()),
                Credentials::Password(Password { username, password }) => {
                    (username.clone(), password.clone())
                }
            };
            let generated = profile.generated_variables();
            let generated =
                generated.filter_map(|name| Some((name.to_owned(), device.variable(name)?)));
            let address = state.fleet.addressing().public(record);
            ExportedDevice {
                id: record.id,
                hostname: record.hostname.clone(),
                address: address.ip().to_string(),
                port: address.port(),
                username,
                password,
                vendor: profile.vendor().to_owned(),
                os: profile.os().to_owned(),
                profile: record.profile.clone(),
                ansible_network_os: profile.ansible_network_os().map(str::to_owned),
                enabled: record.enabled,
                tags: record.tags.clone(),
                generated: generated.collect(),
            }
        })
        .collect();
    let failed = |e: String| ApiError::invalid(format!("cannot write the export: {e}"));
    let (content_type, file, text) = match request.format {
        Format::Json => {
            let text = serde_json::to_string_pretty(&devices);
            let text = text.map_err(|e| failed(e.to_string()))?;
            ("application/json", "devices.json", text)
        }
        Format::Csv => ("text/csv", "devices.csv", csv(&devices)),
        Format::Ansible => {
            let text = serde_saphyr::to_string(&inventory(&devices));
            let text = text.map_err(|e| failed(e.to_string()))?;
            ("application/yaml", "inventory.yaml", text)
        }
    };
    let disposition = format!("attachment; filename=\"{file}\"");
    let headers = [
        (header::CONTENT_TYPE, content_type.to_owned()),
        (header::CONTENT_DISPOSITION, disposition),
    ];
    Ok((headers, text))
}

fn csv(devices: &[ExportedDevice]) -> String {
    let generated: BTreeSet<&String> = devices.iter().flat_map(|d| d.generated.keys()).collect();
    let columns = [
        "id", "hostname", "address", "port", "username", "password", "vendor", "os", "profile",
        "enabled", "tags",
    ];
    let mut header: Vec<String> = columns.map(str::to_owned).into();
    header.extend(generated.iter().map(|name| format!("generated_{name}")));
    let rows = devices.iter().map(|device| {
        let tags: Vec<&str> = device.tags.iter().map(String::as_str).collect();
        let mut row = vec![
            device.id.to_string(),
            device.hostname.clone(),
            device.address.clone(),
            device.port.to_string(),
            device.username.clone(),
            device.password.clone(),
            device.vendor.clone(),
            device.os.clone(),
            device.profile.clone(),
            device.enabled.to_string(),
            tags.join(";"),
        ];
        let value = |name: &&String| device.generated.get(*name).cloned().unwrap_or_default();
        row.extend(generated.iter().map(value));
        row
    });
    let mut text = String::new();
    for row in std::iter::once(header).chain(rows) {
        let cells: Vec<String> = row.iter().map(|cell| quote(cell)).collect();
        text.push_str(&cells.join(","));
        text.push_str("\r\n");
    }
    text
}

fn quote(cell: &str) -> String {
    if cell.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", cell.replace('"', "\"\""))
    } else {
        cell.to_owned()
    }
}

#[derive(Debug, Serialize)]
struct Inventory {
    all: AllHosts,
}

#[derive(Debug, Serialize)]
struct AllHosts {
    hosts: BTreeMap<String, Host>,
    children: BTreeMap<String, Group>,
}

#[derive(Debug, Serialize)]
struct Host {
    ansible_host: String,
    ansible_port: u16,
    ansible_user: String,
    ansible_password: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    ansible_connection: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ansible_network_os: Option<String>,
}

#[derive(Debug, Default, Serialize)]
struct Group {
    hosts: BTreeMap<String, Empty>,
}

/// Written as `{}`.
#[derive(Debug, Serialize)]
struct Empty {}

fn inventory(devices: &[ExportedDevice]) -> Inventory {
    let mut all = AllHosts {
        hosts: BTreeMap::new(),
        children: BTreeMap::new(),
    };
    for device in devices {
        let host = Host {
            ansible_host: device.address.clone(),
            ansible_port: device.port,
            ansible_user: device.username.clone(),
            ansible_password: device.password.clone(),
            // How Ansible reaches the command line of any network platform.
            ansible_connection: device.ansible_network_os.as_ref().map(|_| NETWORK_CLI),
            ansible_network_os: device.ansible_network_os.clone(),
        };
        all.hosts.insert(device.hostname.clone(), host);
        let tags = device.tags.iter().map(|tag| group(&format!("tag_{tag}")));
        for name in tags.chain([group(&device.profile)]) {
            let group = all.children.entry(name).or_default();
            group.hosts.insert(device.hostname.clone(), Empty {});
        }
    }
    Inventory { all }
}

/// Ansible allows only letters, digits and underscores in group names.
fn group(name: &str) -> String {
    let valid = |c: char| if c.is_ascii_alphanumeric() { c } else { '_' };
    let name: String = name.chars().map(valid).collect();
    if name.starts_with(|c: char| c.is_ascii_digit()) {
        format!("_{name}")
    } else {
        name
    }
}
