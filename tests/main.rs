//! The repository's one test harness (bmo-chat's docs/conventions.md, 「Rust builds」): the checks that span the
//! repository and the service's own tests a module per file, the integration tests a module of their own. Every
//! module shares the process; a test that sets what stands for the whole of it runs alone in a process of its own
//! (`bmo_app_testing::alone`).

mod alerts;
mod archived;
mod ask;
mod backlog;
mod cli;
mod config;
mod conversation;
mod designed;
mod draws;
mod estimates;
mod events;
mod file_sends;
mod fixed_lines;
mod form;
mod group_talk_addressed;
mod guidance;
mod integration;
mod lane;
mod line;
mod open_files;
mod openings;
mod parity;
mod presence;
mod progress;
mod quiet;
mod quiet_frame;
mod relay;
mod repository;
mod room_files;
mod room_holders;
mod sentences;
mod shape;
mod talk;
mod talk_times;
mod tool_env;
mod words;
mod writing;
