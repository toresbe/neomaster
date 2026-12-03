//! SSAP, the webOS "second screen" protocol: JSON messages over a websocket. Sans-IO: this
//! module builds the messages and reads the replies; [`crate::client`] moves them.
//!
//! The registration manifest is LG's own remote-app manifest, the one every open-source client
//! sends (aiowebostv, lgtv2, PyWebOSTV). Newer firmware rejects its signature; the client then
//! registers again with the same permissions, unsigned, as aiowebostv 2.x does.

use serde_json::{json, Value};

/// Endpoints neomaster uses.
pub mod uri {
    pub const LAUNCH: &str = "ssap://system.launcher/launch";
    pub const CLOSE: &str = "ssap://system.launcher/close";
    pub const FOREGROUND_APP: &str = "ssap://com.webos.applicationManager/getForegroundAppInfo";
    pub const POWER_STATE: &str = "ssap://com.webos.service.tvpower/power/getPowerState";
    pub const TURN_OFF: &str = "ssap://system/turnOff";
    pub const TURN_ON_SCREEN: &str = "ssap://com.webos.service.tvpower/power/turnOnScreen";
}

const SIGNATURE: &str = "eyJhbGdvcml0aG0iOiJSU0EtU0hBMjU2Iiwia2V5SWQiOiJ0ZXN0LXNpZ25pbmctY2VydCIsInNpZ25hdHVyZVZlcnNpb24iOjF9.hrVRgjCwXVvE2OOSpDZ58hR+59aFNwYDyjQgKk3auukd7pcegmE2CzPCa0bJ0ZsRAcKkCTJrWo5iDzNhMBWRyaMOv5zWSrthlf7G128qvIlpMT0YNY+n/FaOHE73uLrS/g7swl3/qH/BGFG2Hu4RlL48eb3lLKqTt2xKHdCs6Cd4RMfJPYnzgvI4BNrFUKsjkcu+WD4OO2A27Pq1n50cMchmcaXadJhGrOqH5YmHdOCj5NSHzJYrsW0HPlpuAx/ECMeIZYDh6RMqaFM2DXzdKX9NmmyqzJ3o/0lkk/N97gfVRLW5hA29yeAwaCViZNCP8iC9aO0q9fQojoa7NQnAtw==";

const PERMISSIONS: &[&str] = &[
    "LAUNCH",
    "LAUNCH_WEBAPP",
    "APP_TO_APP",
    "CLOSE",
    "TEST_OPEN",
    "TEST_PROTECTED",
    "CONTROL_AUDIO",
    "CONTROL_DISPLAY",
    "CONTROL_INPUT_JOYSTICK",
    "CONTROL_INPUT_MEDIA_RECORDING",
    "CONTROL_INPUT_MEDIA_PLAYBACK",
    "CONTROL_INPUT_TV",
    "CONTROL_POWER",
    "CONTROL_TV_SCREEN",
    "READ_APP_STATUS",
    "READ_CURRENT_CHANNEL",
    "READ_INPUT_DEVICE_LIST",
    "READ_NETWORK_STATE",
    "READ_RUNNING_APPS",
    "READ_TV_CHANNEL_LIST",
    "WRITE_NOTIFICATION_TOAST",
    "READ_POWER_STATE",
    "READ_COUNTRY_INFO",
    "CONTROL_INPUT_TEXT",
    "CONTROL_MOUSE_AND_KEYBOARD",
    "READ_INSTALLED_APPS",
    "READ_SETTINGS",
];

const SIGNED_PERMISSIONS: &[&str] = &[
    "TEST_SECURE",
    "CONTROL_INPUT_TEXT",
    "CONTROL_MOUSE_AND_KEYBOARD",
    "READ_INSTALLED_APPS",
    "READ_LGE_SDX",
    "READ_NOTIFICATIONS",
    "SEARCH",
    "WRITE_SETTINGS",
    "WRITE_NOTIFICATION_ALERT",
    "CONTROL_POWER",
    "READ_CURRENT_CHANNEL",
    "READ_RUNNING_APPS",
    "READ_UPDATE_INFO",
    "UPDATE_FROM_REMOTE_APP",
    "READ_LGE_TV_INPUT_EVENTS",
    "READ_TV_CURRENT_TIME",
];

/// The `register` message. `client_key`: the key the TV gave at pairing (none: the TV shows
/// a pairing prompt). `signed`: send LG's signed manifest (older firmware), else the same
/// permissions unsigned.
pub fn register(client_key: Option<&str>, signed: bool) -> Value {
    let manifest = if signed {
        json!({
            "appVersion": "1.1",
            "manifestVersion": 1,
            "permissions": PERMISSIONS,
            "signatures": [{ "signature": SIGNATURE, "signatureVersion": 1 }],
            "signed": {
                "appId": "com.lge.test",
                "created": "20140509",
                "localizedAppNames": { "": "LG Remote App", "ko-KR": "리모컨 앱", "zxx-XX": "ЛГ Rэмotэ AПП" },
                "localizedVendorNames": { "": "LG Electronics" },
                "permissions": SIGNED_PERMISSIONS,
                "serial": "2f930e2d2cfe083771f68e4fe7bb07",
                "vendorId": "com.lge",
            },
        })
    } else {
        let mut all: Vec<&str> = PERMISSIONS.iter().chain(SIGNED_PERMISSIONS).copied().collect();
        all.sort_unstable();
        all.dedup();
        json!({ "appVersion": "1.1", "manifestVersion": 1, "permissions": all })
    };
    let mut payload = json!({ "forcePairing": false, "pairingType": "PROMPT", "manifest": manifest });
    if let Some(k) = client_key {
        payload["client-key"] = json!(k);
    }
    json!({ "type": "register", "id": "register_0", "payload": payload })
}

/// A `request` message.
pub fn request(id: &str, uri: &str, payload: Option<Value>) -> Value {
    let mut m = json!({ "type": "request", "id": id, "uri": uri });
    if let Some(p) = payload {
        m["payload"] = p;
    }
    m
}

/// A message from the TV, classified.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// The TV shows the pairing prompt; `registered` follows when someone accepts it.
    PairingPrompt,
    /// Paired; the key to send next time.
    Registered {
        client_key: Option<String>,
    },
    /// The answer to request `id`. `returnValue: false` arrives as [`Reply::Error`].
    Response {
        id: String,
        payload: Value,
    },
    Error {
        id: String,
        error: String,
    },
    Other(Value),
}

pub fn parse(text: &str) -> Reply {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return Reply::Other(Value::String(text.into()));
    };
    let id = v.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
    let payload = v.get("payload").cloned().unwrap_or(Value::Null);
    match v.get("type").and_then(Value::as_str) {
        Some("registered") => {
            Reply::Registered { client_key: payload.get("client-key").and_then(Value::as_str).map(str::to_owned) }
        }
        Some("response") if payload.get("pairingType").is_some() && id == "register_0" => Reply::PairingPrompt,
        Some("response") if payload.get("returnValue") == Some(&Value::Bool(false)) => Reply::Error {
            id,
            error: payload
                .get("errorText")
                .or_else(|| payload.get("errorMessage"))
                .and_then(Value::as_str)
                .unwrap_or("returnValue false")
                .to_string(),
        },
        Some("response") => Reply::Response { id, payload },
        Some("error") => Reply::Error { id, error: v.get("error").and_then(Value::as_str).unwrap_or("error").to_string() },
        _ => Reply::Other(v),
    }
}

/// The TV's power state from `getPowerState`'s payload: "Active" is on with the picture up;
/// "Active Standby" (quick start) and "Screen Off" also answer SSAP.
pub fn power_state(payload: &Value) -> Option<&str> {
    payload.get("state").and_then(Value::as_str)
}

/// The foreground app id from `getForegroundAppInfo`'s payload.
pub fn foreground_app(payload: &Value) -> Option<&str> {
    payload.get("appId").and_then(Value::as_str).filter(|a| !a.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_messages() {
        let s = register(None, true);
        assert_eq!(s["type"], "register");
        assert!(s["payload"].get("client-key").is_none());
        assert!(s["payload"]["manifest"]["signatures"].is_array());
        let u = register(Some("k"), false);
        assert_eq!(u["payload"]["client-key"], "k");
        assert!(u["payload"]["manifest"].get("signed").is_none());
        let perms: Vec<&str> =
            u["payload"]["manifest"]["permissions"].as_array().unwrap().iter().map(|p| p.as_str().unwrap()).collect();
        assert!(perms.contains(&"READ_RUNNING_APPS") && perms.contains(&"LAUNCH"));
        assert_eq!(perms.iter().filter(|p| **p == "CONTROL_POWER").count(), 1);
    }

    #[test]
    fn replies() {
        assert_eq!(
            parse(r#"{"type":"response","id":"register_0","payload":{"pairingType":"PROMPT","returnValue":true}}"#),
            Reply::PairingPrompt
        );
        assert_eq!(
            parse(r#"{"type":"registered","id":"register_0","payload":{"client-key":"abc"}}"#),
            Reply::Registered { client_key: Some("abc".into()) }
        );
        assert_eq!(
            parse(r#"{"type":"error","id":"register_0","error":"500 Application error"}"#),
            Reply::Error { id: "register_0".into(), error: "500 Application error".into() }
        );
        assert_eq!(
            parse(r#"{"type":"response","id":"3","payload":{"returnValue":false,"errorText":"no such app"}}"#),
            Reply::Error { id: "3".into(), error: "no such app".into() }
        );
        let r = parse(r#"{"type":"response","id":"4","payload":{"returnValue":true,"appId":"com.webos.app.hdmi2"}}"#);
        let Reply::Response { id, payload } = r else { panic!() };
        assert_eq!(id, "4");
        assert_eq!(foreground_app(&payload), Some("com.webos.app.hdmi2"));
        assert_eq!(power_state(&serde_json::json!({"state":"Active Standby"})), Some("Active Standby"));
    }
}
