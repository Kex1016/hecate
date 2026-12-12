//! `org.freedesktop.impl.portal.AppChooser`: which app opens a file or link, when the
//! frontend's OpenURI has to ask. The shell's "open with" dialog answers (`portal ask`, kind
//! `app_chooser`; contract in [`crate::shell`]); "always use this" is written to
//! `~/.config/hecate-mimeapps.list` here, so the dialog never writes files.
//!
//! The apps are shown last choice first, then the default apps for the content type
//! (`hecate-mimeapps.list`, then `mimeapps.list`, which carries `defaultApps`), then the
//! rest in the frontend's order.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde_json::{Value as Json, json};
use zbus::message::Header;
use zbus::zvariant::{ObjectPath, OwnedValue};
use zbus::{Connection, interface};

use crate::shell::{self, Outcome};

/// `choices` in the order to show them.
pub fn order(choices: &[String], last_choice: &str, defaults: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |id: &str| {
        let id = crate::desktop::bare(id);
        if choices.iter().any(|c| crate::desktop::bare(c) == id) && !out.iter().any(|o| o == id) {
            out.push(id.to_owned());
        }
    };
    if !last_choice.is_empty() {
        push(last_choice);
    }
    for d in defaults {
        push(d);
    }
    for c in choices {
        push(c);
    }
    out
}

/// The apps list the dialog shows.
pub fn apps(ordered: &[String], last_choice: &str, defaults: &[String]) -> Json {
    let last = crate::desktop::bare(last_choice);
    let default = defaults.first().map(|d| crate::desktop::bare(d));
    Json::Array(
        ordered
            .iter()
            .map(|id| {
                let e = crate::desktop::find(id).unwrap_or_default();
                json!({
                    "id": id,
                    "name": if e.name.is_empty() { id.clone() } else { e.name },
                    "icon": e.icon,
                    "comment": e.comment,
                    "default": Some(id.as_str()) == default,
                    "last": id == last,
                })
            })
            .collect(),
    )
}

#[derive(Debug, Clone, Default)]
struct Open {
    choices: Vec<String>,
    content_type: String,
    last_choice: String,
}

/// What the person picked, checked against what was offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picked {
    pub response: u32,
    pub choice: String,
    pub always: bool,
    pub activation_token: Option<String>,
}

/// The shell's answer, checked: a choice that wasn't offered is no answer.
pub fn picked(answer: &Json, offered: &[String]) -> Picked {
    let mut response = shell::response(answer);
    let choice = answer
        .get("choice")
        .and_then(Json::as_str)
        .map(|c| crate::desktop::bare(c).to_owned())
        .unwrap_or_default();
    if response == 0 && !offered.iter().any(|o| crate::desktop::bare(o) == choice) {
        tracing::warn!("app chooser: the shell picked {choice:?}, which wasn't offered");
        response = 2;
    }
    Picked {
        response,
        choice: if response == 0 { choice } else { String::new() },
        always: response == 0 && answer.get("always").and_then(Json::as_bool) == Some(true),
        activation_token: answer
            .get("activation_token")
            .and_then(Json::as_str)
            .filter(|t| !t.is_empty())
            .map(str::to_owned),
    }
}

pub struct Interface {
    pub requests: crate::request::Registry,
    open: Arc<Mutex<HashMap<String, Open>>>,
}

impl Interface {
    pub fn new(requests: crate::request::Registry) -> Interface {
        Interface {
            requests,
            open: Arc::default(),
        }
    }
}

fn opt(options: &HashMap<String, OwnedValue>, key: &str) -> String {
    options
        .get(key)
        .and_then(|v| String::try_from(v.clone()).ok())
        .unwrap_or_default()
}

#[interface(name = "org.freedesktop.impl.portal.AppChooser")]
impl Interface {
    #[allow(clippy::too_many_arguments)]
    async fn choose_application(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        handle: ObjectPath<'_>,
        app_id: &str,
        parent_window: &str,
        choices: Vec<String>,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let sender = header.sender().map(|s| s.to_string());
        let request = match self.requests.export(handle, sender.as_deref()).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("app chooser: {e}");
                return (2, HashMap::new());
            }
        };
        let content_type = opt(&options, "content_type");
        let last_choice = opt(&options, "last_choice");
        let token = opt(&options, "activation_token");
        let defaults = crate::mimeapps::defaults_for(&content_type);
        let ordered = order(&choices, &last_choice, &defaults);
        let id = request.path().to_string();
        self.open.lock().unwrap().insert(
            id.clone(),
            Open {
                choices: choices.clone(),
                content_type: content_type.clone(),
                last_choice: last_choice.clone(),
            },
        );
        let q = json!({
            "kind": "app_chooser",
            "app_id": app_id,
            "app_name": crate::desktop::display_name(app_id),
            "app_icon": crate::desktop::find(app_id).unwrap_or_default().icon,
            "parent_window": parent_window,
            "content_type": content_type,
            "uri": opt(&options, "uri"),
            "filename": opt(&options, "filename"),
            "last_choice": last_choice,
            "activation_token": token,
            "modal": options.get("modal").and_then(|v| bool::try_from(v.clone()).ok()).unwrap_or(true),
            "apps": apps(&ordered, &last_choice, &defaults),
        });
        let outcome = shell::ask(&request, q).await;
        let offered = self
            .open
            .lock()
            .unwrap()
            .remove(&id)
            .map(|o| o.choices)
            .unwrap_or(choices);
        let out = match outcome {
            Outcome::Answered(answer) => {
                let p = picked(&answer, &offered);
                let mut results = HashMap::new();
                if p.response == 0 {
                    if p.always && !content_type.is_empty() {
                        match crate::mimeapps::set_default(&content_type, &p.choice) {
                            Ok(()) => tracing::info!("app chooser: {content_type} -> {} (always)", p.choice),
                            Err(e) => tracing::warn!("app chooser: writing {}: {e}", crate::mimeapps::FILE),
                        }
                    }
                    results.insert(
                        "choice".to_owned(),
                        OwnedValue::try_from(zbus::zvariant::Value::from(p.choice.as_str())).unwrap(),
                    );
                    let token = p.activation_token.unwrap_or(token);
                    if !token.is_empty() {
                        results.insert(
                            "activation_token".to_owned(),
                            OwnedValue::try_from(zbus::zvariant::Value::from(token.as_str())).unwrap(),
                        );
                    }
                }
                (p.response, results)
            }
            Outcome::Closed => (2, HashMap::new()),
            Outcome::Refused(why) => {
                crate::refuse::tell(conn, app_id, "an app to open something with", &why.0).await;
                (2, HashMap::new())
            }
        };
        request.finish().await;
        out
    }

    async fn update_choices(&self, handle: ObjectPath<'_>, choices: Vec<String>) {
        let id = handle.to_string();
        let open = {
            let mut map = self.open.lock().unwrap();
            let Some(open) = map.get_mut(&id) else { return };
            open.choices = choices.clone();
            open.clone()
        };
        let defaults = crate::mimeapps::defaults_for(&open.content_type);
        let ordered = order(&choices, &open.last_choice, &defaults);
        shell::update(
            &id,
            json!({ "apps": apps(&ordered, &open.last_choice, &defaults) }),
        )
        .await;
    }
}
