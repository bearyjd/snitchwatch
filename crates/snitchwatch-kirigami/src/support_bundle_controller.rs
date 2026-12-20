//! Immutable preview and explicit local save for the Status support sheet.
use std::{path::PathBuf, pin::Pin, sync::Arc};

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;
use snitchwatch_bridge::auth::Token;

use crate::{
    analysis_export::{save_support_bundle, Durability, SaveError, SavedArtifact},
    bridge_runtime,
    support_bundle::{self, Bridge, BuildError, Metadata, Options, Preview, Unavailable},
};

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("qt_runtime.h");
        #[namespace = "snitchwatch"]
        #[rust_name = "kf6_build_version"]
        fn kf6BuildVersion() -> QString;
        #[namespace = "snitchwatch"]
        #[rust_name = "open_local_folder"]
        fn openLocalFolder(path: &QString) -> bool;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qproperty(bool, busy)]
        #[qproperty(bool, saving)]
        #[qproperty(bool, preview_ready, cxx_name = "previewReady")]
        #[qproperty(QString, preview_text, cxx_name = "previewText")]
        #[qproperty(QString, status_text, cxx_name = "statusText")]
        #[qproperty(QString, size_text, cxx_name = "sizeText")]
        #[qproperty(QString, saved_location, cxx_name = "savedLocation")]
        type SupportBundleController = super::SupportBundleControllerRust;

        #[qinvokable]
        #[cxx_name = "requestPreview"]
        fn request_preview(self: Pin<&mut SupportBundleController>, crash_log: bool, gui_log: bool);
        #[qinvokable]
        fn cancel(self: Pin<&mut SupportBundleController>);
        #[qinvokable]
        fn save(self: Pin<&mut SupportBundleController>);
        #[qinvokable]
        #[cxx_name = "openFolder"]
        fn open_folder(self: Pin<&mut SupportBundleController>);
    }
    impl cxx_qt::Threading for SupportBundleController {}
}

#[derive(Default)]
pub struct SupportBundleControllerRust {
    busy: bool,
    saving: bool,
    preview_ready: bool,
    preview_text: QString,
    status_text: QString,
    size_text: QString,
    saved_location: QString,
    generation: u64,
    pending: Option<tokio::task::AbortHandle>,
    artifact: Option<Arc<str>>,
    saved_folder: Option<PathBuf>,
}

impl Drop for SupportBundleControllerRust {
    fn drop(&mut self) {
        if let Some(pending) = self.pending.take() {
            pending.abort();
        }
    }
}

fn gather(
    bridge: Bridge,
    options: Options,
    metadata: Metadata,
    token: Option<Token>,
) -> Result<Preview, BuildError> {
    let home = std::env::var("HOME").ok();
    support_bundle::assemble(
        bridge,
        options,
        metadata,
        &crate::paths::crash_log_path(),
        &crate::paths::gui_log_path(),
        home.as_deref(),
        token.as_ref().map(Token::as_str),
    )
}

impl qobject::SupportBundleController {
    fn cancel(mut self: Pin<&mut Self>) {
        if self.saving {
            return;
        }
        {
            let mut rust = self.as_mut().rust_mut();
            rust.generation = rust.generation.wrapping_add(1);
            if let Some(pending) = rust.pending.take() {
                pending.abort();
            }
            rust.artifact = None;
            rust.saved_folder = None;
        }
        self.as_mut().set_busy(false);
        self.as_mut().set_preview_ready(false);
        self.as_mut().set_preview_text(QString::default());
        self.as_mut().set_status_text(QString::default());
        self.as_mut().set_size_text(QString::default());
        self.set_saved_location(QString::default());
    }

    fn request_preview(mut self: Pin<&mut Self>, crash_log: bool, gui_log: bool) {
        if self.busy || self.saving {
            return;
        }
        self.as_mut().cancel();
        self.as_mut().set_busy(true);
        self.as_mut()
            .set_status_text(QString::from("Preparing support bundle preview…"));
        let generation = self.generation;
        let metadata = Metadata {
            qt: crate::about_model::qobject::qt_runtime_version().to_string(),
            kf6: qobject::kf6_build_version().to_string(),
        };
        let options = Options {
            crash: crash_log,
            gui: gui_log,
        };
        let qt = self.qt_thread();
        let deliver = move |result| {
            let _ = qt.queue(move |mut controller| {
                controller.as_mut().finish_preview(generation, result)
            });
        };
        if let Some(handles) = bridge_runtime::handles() {
            let runtime = handles.runtime().clone();
            let task = runtime.spawn(async move {
                let (bridge, token) = handles.request_support_bundle().await;
                let result =
                    tokio::task::spawn_blocking(move || gather(bridge, options, metadata, token))
                        .await
                        .unwrap_or(Err(BuildError::Redaction));
                deliver(result);
            });
            self.as_mut().rust_mut().pending = Some(task.abort_handle());
        } else if std::thread::Builder::new()
            .spawn(move || {
                deliver(gather(
                    Bridge::Unavailable(Unavailable::NotConnected, Vec::new()),
                    options,
                    metadata,
                    None,
                ));
            })
            .is_err()
        {
            self.finish_preview(generation, Err(BuildError::Redaction));
        }
    }

    fn finish_preview(
        mut self: Pin<&mut Self>,
        generation: u64,
        result: Result<Preview, BuildError>,
    ) {
        if self.generation != generation {
            return;
        }
        self.as_mut().rust_mut().pending = None;
        self.as_mut().set_busy(false);
        match result {
            Ok(preview) => {
                let artifact: Arc<str> = preview.text.into();
                self.as_mut()
                    .set_preview_text(QString::from(artifact.as_ref()));
                self.as_mut().set_size_text(QString::from(&preview.details));
                self.as_mut().rust_mut().artifact = Some(artifact);
                self.as_mut().set_preview_ready(true);
                self.set_status_text(QString::from("Review the preview before saving."));
            }
            Err(error) => {
                tracing::warn!("support bundle preview refused");
                self.set_status_text(QString::from(error.text()));
            }
        }
    }

    fn save(mut self: Pin<&mut Self>) {
        if self.busy || self.saving || !self.preview_ready {
            return;
        }
        let Some(artifact) = self.artifact.clone() else {
            return;
        };
        let current_token = bridge_runtime::handles().and_then(|handles| handles.support_token());
        if support_bundle::contains_token(&artifact, current_token.as_ref().map(Token::as_str)) {
            self.as_mut().cancel();
            self.set_status_text(QString::from(BuildError::Token.text()));
            return;
        }
        let qt = self.qt_thread();
        self.as_mut().set_saving(true);
        self.as_mut()
            .set_status_text(QString::from("Saving support bundle…"));
        if std::thread::Builder::new()
            .spawn(move || {
                let result =
                    save_support_bundle(&crate::paths::support_bundles_dir(), artifact.as_bytes());
                let _ = qt.queue(move |mut controller| controller.as_mut().finish_save(result));
            })
            .is_err()
        {
            self.finish_save(Err(SaveError::Create));
        }
    }

    fn finish_save(mut self: Pin<&mut Self>, result: Result<SavedArtifact, SaveError>) {
        self.as_mut().set_saving(false);
        match result {
            Ok(saved) => {
                self.as_mut().set_preview_ready(false);
                self.as_mut()
                    .set_saved_location(QString::from(saved.path.to_string_lossy().as_ref()));
                self.as_mut().rust_mut().saved_folder = saved.path.parent().map(PathBuf::from);
                self.set_status_text(QString::from(match saved.durability {
                    Durability::Confirmed => "Support bundle saved.",
                    Durability::Unconfirmed => {
                        "The file was saved, but its durability could not be confirmed."
                    }
                }));
            }
            Err(SaveError::UnsafeDirectory) => {
                self.set_status_text(QString::from(
                    "The support bundle directory is not private or is unsafe.",
                ));
            }
            Err(_) => self.set_status_text(QString::from("Could not save the support bundle.")),
        }
    }

    fn open_folder(self: Pin<&mut Self>) {
        let Some(folder) = self.saved_folder.as_ref() else {
            return;
        };
        if !qobject::open_local_folder(&QString::from(folder.to_string_lossy().as_ref())) {
            self.set_status_text(QString::from("Could not open the support bundle folder."));
        }
    }
}
