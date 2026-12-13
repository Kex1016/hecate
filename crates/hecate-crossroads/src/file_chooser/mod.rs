//! `org.freedesktop.impl.portal.FileChooser` (F3): `OpenFile`, `SaveFile` and `SaveFiles`,
//! answered by Satchel itself, `hecate-satchel --portal` (plan part 8, "As the portal's file
//! chooser"): the same browser as a dialog of the app that asked, parented to its window
//! through xdg-foreign, with a row for the app's filters and choices.
//!
//! # The contract with `hecate-satchel --portal`
//!
//! Crossroads starts one Satchel per call, writes one JSON object ([`options::Ask`]) and a
//! newline to its stdin, and reads its stdout to the end:
//!
//! | Field | Meaning |
//! | --- | --- |
//! | `version` | 1 |
//! | `kind` | `open`, `save` or `save_files` |
//! | `app_id`, `app_name` | who asked (the name from its desktop file) |
//! | `parent_window` | `wayland:<xdg-foreign v2 handle>`, `x11:<xid>` or empty |
//! | `title`, `accept_label` | the app's words (mnemonics taken out); empty for Satchel's own |
//! | `modal`, `multiple`, `directory` | as the portal says; `directory` is always on for `save_files` |
//! | `filters` | `[{"name", "rules": [{"kind": "glob" \| "mime", "pattern"}]}]`, the app's current filter included |
//! | `current_filter` | index into `filters`, or null |
//! | `choices` | `[{"id", "label", "options": [{"id", "label"}], "value"}]`; no options: a switch, `"true"`/`"false"` |
//! | `folder` | where to start, a `file://` URI, or empty (home) |
//! | `name`, `file` | save: the name to offer, and the file being saved again (a URI) |
//! | `files` | save_files: the names that will be written into the folder (shown only) |
//!
//! Satchel prints one line when the person is done, then exits:
//! `{"response": 0|1|2, "uris": [...], "choices": [[id, value]], "current_filter": n,
//! "folder": "<uri>"}`. `uris` are `file://` (the chosen files, or folders in folder mode);
//! `folder` is where the person ended up. For `save_files` Crossroads makes the URIs itself:
//! each name in `folder`, numbered (`a (2).txt`) where it would replace a file. Satchel asks
//! before a save replaces a file, so Crossroads doesn't.
//!
//! When the frontend closes the request, Satchel gets SIGTERM (SIGKILL two seconds later).
//! Its window is tinted gold through hecate's socket once it maps.
//!
//! # Where it starts
//!
//! The file being saved again's folder, else `current_folder`, else the folder this app's
//! last chooser ended in (`$XDG_STATE_HOME/hecate-crossroads/file-chooser.json`), else home.
//!
//! # When Satchel can't answer
//!
//! Not installed, or it ends within [`satchel::EARLY`] without answering (it never showed a
//! window): the call goes to GTK's backend ([`gtk`]). Without GTK either, or when Satchel
//! stops later without an answer, the request answers 2 and the person gets a notification.

pub mod answer;
pub mod gtk;
pub mod last;
pub mod options;
pub mod satchel;
pub mod uri;

use std::collections::HashMap;

use zbus::message::Header;
use zbus::zvariant::{ObjectPath, OwnedValue};
use zbus::{Connection, interface};

use options::Kind;
use satchel::{Failure, Run};

pub struct Interface {
    pub requests: crate::request::Registry,
}

type Results = (u32, HashMap<String, OwnedValue>);

impl Interface {
    #[allow(clippy::too_many_arguments)]
    async fn choose(
        &self,
        kind: Kind,
        header: &Header<'_>,
        conn: &Connection,
        handle: ObjectPath<'_>,
        app_id: &str,
        parent_window: &str,
        title: &str,
        options: HashMap<String, OwnedValue>,
    ) -> Results {
        let method = match kind {
            Kind::Open => "OpenFile",
            Kind::Save => "SaveFile",
            Kind::SaveFiles => "SaveFiles",
        };
        let mut parsed = options::parse(kind, app_id, parent_window, title, &options);
        let store = last::default_path();
        let remembered = store.as_deref().and_then(|p| last::get(p, app_id));
        parsed.ask.folder = options::start_folder(
            parsed.current_file.as_deref(),
            parsed.current_folder.as_deref(),
            remembered,
        )
        .as_deref()
        .and_then(uri::from_path)
        .unwrap_or_default();

        let sender = header.sender().map(|s| s.to_string());
        let request = match self.requests.export(handle.clone(), sender.as_deref()).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("file chooser: {e}");
                return (2, HashMap::new());
            }
        };
        let run = match satchel::program() {
            Some(program) => {
                tracing::debug!(
                    "file chooser: {method} for {app_id:?} through {}",
                    program.display()
                );
                satchel::run(&program, &parsed.ask, request.closed_owned()).await
            }
            None => Run::Failed(Failure::Early("hecate-satchel isn't installed".into())),
        };
        let out = match run {
            Run::Answered(a) => {
                let (response, results) =
                    answer::results(&a, kind, parsed.ask.multiple, &parsed.filters, &parsed.files);
                if response == 0
                    && let (Some(store), Some(folder)) = (&store, answer::folder_to_remember(&a))
                    && let Err(e) = last::set(store, app_id, &folder)
                {
                    tracing::debug!("file chooser: remembering the folder: {e}");
                }
                (response, results)
            }
            Run::Closed => (2, HashMap::new()),
            Run::Failed(Failure::Early(why)) if !request.is_closed() => {
                tracing::warn!("file chooser: {why}; asking GTK's chooser instead");
                match gtk::forward(
                    conn,
                    method,
                    &handle,
                    app_id,
                    parent_window,
                    title,
                    &options,
                    &request,
                )
                .await
                {
                    Ok(r) => r,
                    Err(e) => {
                        tracing::info!("file chooser: GTK: {e}");
                        crate::refuse::tell(
                            conn,
                            app_id,
                            what(kind),
                            &format!("{why}, and GTK's chooser isn't there either"),
                        )
                        .await;
                        (2, HashMap::new())
                    }
                }
            }
            Run::Failed(Failure::Early(_)) => (2, HashMap::new()),
            Run::Failed(Failure::Late(why)) => {
                crate::refuse::tell(conn, app_id, what(kind), &why).await;
                (2, HashMap::new())
            }
        };
        request.finish().await;
        out
    }
}

fn what(kind: Kind) -> &'static str {
    match kind {
        Kind::Open => "a file to open",
        Kind::Save => "a place to save a file",
        Kind::SaveFiles => "a folder to save files in",
    }
}

#[interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl Interface {
    #[allow(clippy::too_many_arguments)]
    async fn open_file(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        handle: ObjectPath<'_>,
        app_id: &str,
        parent_window: &str,
        title: &str,
        options: HashMap<String, OwnedValue>,
    ) -> Results {
        self.choose(
            Kind::Open,
            &header,
            conn,
            handle,
            app_id,
            parent_window,
            title,
            options,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn save_file(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        handle: ObjectPath<'_>,
        app_id: &str,
        parent_window: &str,
        title: &str,
        options: HashMap<String, OwnedValue>,
    ) -> Results {
        self.choose(
            Kind::Save,
            &header,
            conn,
            handle,
            app_id,
            parent_window,
            title,
            options,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn save_files(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        handle: ObjectPath<'_>,
        app_id: &str,
        parent_window: &str,
        title: &str,
        options: HashMap<String, OwnedValue>,
    ) -> Results {
        self.choose(
            Kind::SaveFiles,
            &header,
            conn,
            handle,
            app_id,
            parent_window,
            title,
            options,
        )
        .await
    }
}
