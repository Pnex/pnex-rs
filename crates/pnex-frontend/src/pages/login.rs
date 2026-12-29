//! Login page: official logo wordmark on a white card, over the header
//! gerbe (`[data-pnex-gerbe]`, assets/tron-gerbe.js) stretched full screen
//! on the dark teal gradient, with more and thinner beams.
//!
//! Login is a **PKCE redirect** to Rauthy via the backend proxy (no
//! password form in the UI); account creation and reset go through
//! the Rauthy UI pages (register/account).

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::api;
use crate::i18n;

/// Number of `login-quote-*` keys in the locales.
const QUOTES: usize = 22;

#[component]
pub fn Login() -> Element {
    // The three actions go through the same PKCE flow on every target:
    // web = browser redirect, native = system browser + backend bridge
    // (auth/native.rs).
    let signin = move |_| api::auth::start_pkce_login(None);
    let register = move |_| api::auth::start_pkce_login(Some("register"));
    let reset = move |_| api::auth::start_pkce_login(Some("reset"));
    let mut theme = use_signal(|| {
        use crate::storage::{local, KeyValueStorage, KEY_THEME};
        crate::state::theme::normalize(&local().get(KEY_THEME).unwrap_or_default()).to_string()
    });
    // One of the `login-quote-*` lines, drawn once per visit.
    let quote = use_hook(|| {
        let mut byte = [0u8; 1];
        let _ = getrandom::getrandom(&mut byte);
        format!("login-quote-{}", 1 + byte[0] as usize % QUOTES)
    });

    rsx! {
        Backdrop {
            div { class: "max-w-[30rem] w-full",
                div { class: "bg-white/95 rounded-2xl shadow-2xl p-8 space-y-8",
                    // Branding: official wordmark — the logo already holds
                    // the name, no redundant text title.
                    div { class: "text-center",
                        // Navy letters on the light card; the white variant on the night theme.
                        img {
                            src: asset!("/assets/logo.png"),
                            alt: "PNeX",
                            class: "mx-auto h-16 w-auto mb-5 dark:hidden",
                        }
                        img {
                            src: asset!("/assets/logo-light.png"),
                            alt: "PNeX",
                            class: "mx-auto h-16 w-auto mb-5 hidden dark:block",
                        }
                        p { class: "text-sm text-gray-600 mb-1", {t!("login-tagline")} }
                        p { class: "text-xs text-gray-500", {t!(& quote)} }
                    }

                    // Actions
                    div { class: "space-y-4",
                        button {
                            // `text-[#fff]`: the night theme remaps `white`, the fixed teal fill does not change.
                            class: "w-full flex justify-center items-center py-3 px-4 rounded-lg text-sm font-semibold text-[#fff] \
                                        bg-gradient-to-r from-[#187891] to-[#13627a] hover:from-[#13627a] hover:to-[#0f4f63] \
                                        shadow-md hover:shadow-lg transform hover:-translate-y-0.5 transition-[translate,box-shadow] duration-150 ease-out-ui",
                            onclick: signin,
                            {t!("login-signin")}
                        }
                        div { class: "flex items-center justify-between text-sm",
                            button {
                                class: "text-signal-600 hover:text-signal-700 font-medium",
                                onclick: register,
                                {t!("login-register")}
                            }
                            button {
                                class: "text-gray-500 hover:text-gray-700",
                                onclick: reset,
                                {t!("login-reset")}
                            }
                        }
                        // Self-hosted server selection built into the
                        // page (Bitwarden-style) — web: renders nothing.
                        crate::pages::server_url::SelfHostedSection {}
                    }

                    div { class: "pt-6 border-t border-gray-200 flex items-center justify-between",
                        p { class: "text-xs text-gray-500", {t!("login-footer")} }
                        div { class: "flex items-center gap-2",
                            // Before login the choice lives in local storage; the profile wins after.
                            select {
                                class: "text-xs border border-gray-300 rounded-lg px-2 py-1 bg-white text-gray-700",
                                aria_label: t!("profile-theme"),
                                value: "{theme}",
                                onchange: move |event| {
                                    crate::state::theme::apply(&event.value());
                                    theme.set(event.value());
                                },
                                option { value: "light", {t!("profile-theme-light")} }
                                option { value: "dark", {t!("profile-theme-dark")} }
                                option { value: "auto", {t!("profile-theme-auto")} }
                            }
                            select {
                                class: "text-xs border border-gray-300 rounded-lg px-2 py-1 bg-white text-gray-700",
                                value: "{i18n::current_tag()}",
                                onchange: move |event| i18n::set_locale(&event.value()),
                                option { value: "fr-FR", "Français" }
                                option { value: "en-US", "English" }
                            }
                        }
                    }
                    // App version — visible before any login:
                    // the clean refusal (compatibility gate) relies
                    // on a clear identification of both sides.
                    p { class: "pt-3 text-center text-xs text-gray-500",
                        {t!("login-app-version", version : crate ::version::APP_VERSION)}
                    }
                }
            }
        }
    }
}

/// The login backdrop, shared by every full-screen state before the shell
/// (boot, boot failure, gates): dark teal gradient, header gerbe full
/// screen, children centred. `still`: a grey gerbe that does not move, for
/// the failure screens (something is wrong, nothing is running).
#[component]
pub fn Backdrop(children: Element, #[props(default)] still: bool) -> Element {
    let gerbe = if still {
        "--gerbe-glow: 0.6; --gerbe-count: 5; --gerbe-lw: 0.06; --gerbe-speed: 0; --gerbe-sway: 0; filter: grayscale(1) opacity(0.6)"
    } else {
        "--gerbe-glow: 0.6; --gerbe-count: 5; --gerbe-lw: 0.06"
    };
    rsx! {
        div {
            class: "relative min-h-screen overflow-hidden",
            style: "background: linear-gradient(135deg, #040d10 0%, #0b2830 100%)",
            // The header gerbe, full screen; tron-gerbe.js reads `--gerbe-*`
            // overrides from the host. Without WebGL2 the gradient stays.
            div {
                class: "pointer-events-none absolute inset-0",
                style: gerbe,
                "data-pnex-gerbe": "on",
                aria_hidden: "true",
            }
            div { class: "relative z-10 min-h-screen flex items-center justify-center px-4",
                {children}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn quotes_match_both_locales() {
        for ftl in [
            include_str!("../../locales/fr-FR.ftl"),
            include_str!("../../locales/en-US.ftl"),
        ] {
            let count = ftl
                .lines()
                .filter(|l| l.starts_with("login-quote-"))
                .count();
            assert_eq!(count, super::QUOTES);
        }
    }
}
