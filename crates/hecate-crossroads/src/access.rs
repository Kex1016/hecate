//! `org.freedesktop.impl.portal.Access`: the generic allow/deny question the frontend asks
//! for the camera, location and the like. The shell's dialog answers (`portal ask`, kind
//! `access`; contract in [`crate::shell`]); without it the request is refused.

use std::collections::HashMap;

use serde_json::{Value as Json, json};
use zbus::message::Header;
use zbus::zvariant::{ObjectPath, OwnedValue};
use zbus::{Connection, interface};

use crate::shell::{self, Outcome};

/// A choice as the frontend sends it: id, label, options (id, label), default.
pub type Choice = (String, String, Vec<(String, String)>, String);

/// The question for the shell.
pub fn question(
    app_id: &str,
    parent_window: &str,
    title: &str,
    subtitle: &str,
    body: &str,
    options: &HashMap<String, OwnedValue>,
) -> Json {
    let s = |k: &str| -> String {
        options
            .get(k)
            .and_then(|v| String::try_from(v.clone()).ok())
            .unwrap_or_default()
    };
    let modal = options
        .get("modal")
        .and_then(|v| bool::try_from(v.clone()).ok())
        .unwrap_or(true);
    let choices: Vec<Choice> = options
        .get("choices")
        .and_then(|v| Vec::<Choice>::try_from(v.clone()).ok())
        .unwrap_or_default();
    let entry = crate::desktop::find(app_id).unwrap_or_default();
    json!({
        "kind": "access",
        "app_id": app_id,
        "app_name": crate::desktop::display_name(app_id),
        "app_icon": entry.icon,
        "parent_window": parent_window,
        "title": title,
        "subtitle": subtitle,
        "body": body,
        "icon": s("icon"),
        "grant_label": s("grant_label"),
        "deny_label": s("deny_label"),
        "modal": modal,
        "choices": choices.iter().map(|(id, label, opts, default)| json!({
            "id": id,
            "label": label,
            "options": opts.iter().map(|(i, l)| json!({ "id": i, "label": l })).collect::<Vec<_>>(),
            "default": default,
        })).collect::<Vec<_>>(),
    })
}

/// The portal's answer from the shell's. Choices go back only when the person allowed.
pub fn results(answer: &Json) -> (u32, HashMap<String, OwnedValue>) {
    let response = shell::response(answer);
    let mut out = HashMap::new();
    if response == 0
        && let Some(list) = answer.get("choices").and_then(Json::as_array)
    {
        let pairs: Vec<(String, String)> = list
            .iter()
            .filter_map(|p| {
                let p = p.as_array()?;
                Some((p.first()?.as_str()?.to_owned(), p.get(1)?.as_str()?.to_owned()))
            })
            .collect();
        if let Ok(v) = OwnedValue::try_from(zbus::zvariant::Value::from(pairs)) {
            out.insert("choices".to_owned(), v);
        }
    }
    (response, out)
}

pub struct Interface {
    pub requests: crate::request::Registry,
}

#[interface(name = "org.freedesktop.impl.portal.Access")]
impl Interface {
    #[allow(clippy::too_many_arguments)]
    async fn access_dialog(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        handle: ObjectPath<'_>,
        app_id: &str,
        parent_window: &str,
        title: &str,
        subtitle: &str,
        body: &str,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let sender = header.sender().map(|s| s.to_string());
        let request = match self.requests.export(handle, sender.as_deref()).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("access: {e}");
                return (2, HashMap::new());
            }
        };
        let q = question(app_id, parent_window, title, subtitle, body, &options);
        let out = match shell::ask(&request, q).await {
            Outcome::Answered(answer) => results(&answer),
            Outcome::Closed => (2, HashMap::new()),
            Outcome::Refused(why) => {
                crate::refuse::tell(conn, app_id, "a permission", &why.0).await;
                (2, HashMap::new())
            }
        };
        request.finish().await;
        out
    }
}
