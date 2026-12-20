//! The page side of pinning (VL004, `design/views.md` "Pinning"): "Pin" and "Unpin"
//! of the context menu, and the banner when it failed.

use std::time::Duration;

use leptos::{prelude::*, task::spawn_local};

use super::context_menu::MenuTarget;
use crate::tasks::{api::error_code, messages::task_error_message, pin_api::set_pinned};

/// How long the error banner stays.
const BANNER_SECS: u64 = 10;

/// The pinning state of a page. `Copy`, like the other page state.
#[derive(Clone, Copy)]
pub struct Pinning {
    /// The error code of the latest attempt, if it failed.
    error: RwSignal<Option<String>>,
    /// The page's counter that makes its list (or pane) fetch again.
    refresh: RwSignal<u32>,
}

impl Pinning {
    /// Nothing failed. `refresh` is the page's refetch counter.
    pub fn new(refresh: RwSignal<u32>) -> Self {
        Self {
            error: RwSignal::new(None),
            refresh,
        }
    }

    /// "Pin" or "Unpin" on `target`, whichever applies. The pane fetches again and
    /// shows the result; success needs no banner.
    pub fn toggle(self, target: MenuTarget) {
        let Some((view, pinned)) = target.pin_state() else {
            return;
        };
        self.error.set(None);
        spawn_local(async move {
            if let Err(e) = set_pinned(view, !pinned).await {
                self.error.set(Some(error_code(&e)));
                set_timeout(
                    move || self.error.set(None),
                    Duration::from_secs(BANNER_SECS),
                );
            }
            self.refresh.update(|n| *n += 1);
        });
    }
}

/// The banner at the bottom of the window when pinning failed.
#[component]
pub fn PinError(state: Pinning) -> impl IntoView {
    move || {
        state.error.get().map(|code| {
            view! { <p class="undo-banner failed" role="alert">{task_error_message(&code)}</p> }
        })
    }
}
