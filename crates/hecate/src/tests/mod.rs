//! Integration tests: the compositor runs headless in-process and real Wayland clients talk
//! to it over a socket pair. Render tests use a surfaceless EGL renderer (Mesa llvmpipe in the
//! Nix devShell) and check pixels.

mod a11y_keys;
mod alt_tab;
mod animations;
mod blobs;
mod blur;
mod chord;
mod client;
mod client_death;
mod decorations;
mod ext_workspace;
mod fixture;
mod focus_grab;
mod foreign_toplevel;
mod gaming;
mod gamma;
mod haiiro;
mod image_copy_capture;
mod input;
mod input_method;
mod input_settings;
mod ipc;
mod layers;
mod lock;
mod mirror;
mod output_management;
mod output_power;
mod output_profiles;
mod overview;
mod pointer_lock;
mod popup_grab;
mod protocols;
mod remote;
mod render;
mod screencopy;
mod shortcuts;
mod slots;
mod splash;
mod sync;
mod virtual_output;
mod window_rules;
mod windows;
mod workspaces;
mod xwayland;
mod zoom;
