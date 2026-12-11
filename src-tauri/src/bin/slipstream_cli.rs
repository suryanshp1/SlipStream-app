//! `slipstream-cli` — Headless macOS CLI over `0600` Unix Domain Socket (`ipc.sock`).
//!
//! Powers Terminal automation, Apple Shortcuts, and the Raycast Extension without
//! waking or allocating `WKWebView` (PRD FR-12).

use std::{
    io::{ErrorKind, Write},
    path::PathBuf,
};

use slipstream_core::{
    mcp::run_stdio_mcp_server,
    services::{default_ipc_socket_path, send_unix_socket_command, UnixSocketCommand},
};

fn write_stdout_line(text: &str) {
    let mut out = std::io::stdout().lock();
    if let Err(e) = writeln!(out, "{text}") {
        if e.kind() == ErrorKind::BrokenPipe {
            std::process::exit(0);
        }
        eprintln!("stdout write error: {e}");
        std::process::exit(1);
    }
}

fn print_usage() {
    write_stdout_line(
        "Slipstream CLI v1.0.0 — Zero-Footprint macOS BitTorrent Control (100% Free & Ad-Free)

USAGE:
  slipstream-cli [--socket <path>] [--json] <COMMAND>

COMMANDS:
  status                         Show global speeds, VPN Shield lock, and battery/disk guard
  list                           List active and queued torrents
  add <magnet-or-url> [--stream] Add a magnet or .torrent path (optional --stream / --purge)
  pause <id|hash|all>            Pause a torrent or all transfers
  resume <id|hash|all>           Resume a torrent or all transfers
  alt-speed                      Toggle Turtle / Alt-Speed bandwidth limiter
  vpn                            Run live kernel IP_BOUND_IF & macOS Tahoe DNS leak check
  stream <id|hash> [iina|vlc]    Launch HTTP 206 byte-range stream in IINA or VLC
  search <query>                 Search across all 12 built-in free engines + Torznab/Cardigann
  mcp                            Run Model Context Protocol (MCP) stdio server over ipc.sock",
    );
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        print_usage();
        return;
    }

    let mut sock_path: PathBuf = default_ipc_socket_path();
    let mut json_mode = false;
    let mut positional: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--socket" if i + 1 < args.len() => {
                sock_path = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--json" => {
                json_mode = true;
                i += 1;
            }
            other => {
                positional.push(other.to_string());
                i += 1;
            }
        }
    }

    if positional.is_empty() {
        print_usage();
        return;
    }

    if positional[0] == "mcp" {
        if let Err(e) = run_stdio_mcp_server(sock_path).await {
            eprintln!("MCP server error: {e}");
            std::process::exit(1);
        }
        return;
    }

    let cmd = match positional[0].as_str() {
        "status" => UnixSocketCommand::Status,
        "list" | "ls" => UnixSocketCommand::List,
        "add" => {
            let Some(target) = positional.get(1).cloned() else {
                eprintln!("Error: `add` requires a magnet URI or .torrent path");
                std::process::exit(1);
            };
            let seq = positional.iter().any(|a| a == "--stream" || a == "--seq");
            let purge = positional.iter().any(|a| a == "--purge");
            UnixSocketCommand::Add {
                target,
                sequential: Some(seq),
                watch_and_purge: Some(purge),
                paused: None,
                selected_files: None,
                save_path: None,
                category: None,
            }
        }
        "pause" => match positional.get(1).map(|s| s.as_str()) {
            Some("all") | None => UnixSocketCommand::PauseAll,
            Some(t) => UnixSocketCommand::Pause {
                target: t.to_string(),
            },
        },
        "resume" => match positional.get(1).map(|s| s.as_str()) {
            Some("all") | None => UnixSocketCommand::ResumeAll,
            Some(t) => UnixSocketCommand::Resume {
                target: t.to_string(),
            },
        },
        "alt-speed" | "turtle" => UnixSocketCommand::ToggleAltSpeed,
        "vpn" => UnixSocketCommand::VpnStatus,
        "stream" => {
            let Some(target) = positional.get(1).cloned() else {
                eprintln!("Error: `stream` requires a torrent ID or info_hash");
                std::process::exit(1);
            };
            let player = positional.get(2).cloned();
            UnixSocketCommand::Stream { target, player }
        }
        "search" => {
            let query = positional[1..].join(" ").trim().to_string();
            if query.is_empty() {
                eprintln!("Error: `search` requires a query string");
                std::process::exit(1);
            }
            UnixSocketCommand::Search {
                query,
                category: None,
                sort_by: None,
                min_seeders: None,
                deep: None,
            }
        }
        unknown => {
            eprintln!("Unknown command '{}'\n", unknown);
            print_usage();
            std::process::exit(1);
        }
    };

    match send_unix_socket_command(&sock_path, &cmd).await {
        Ok(resp) => {
            if json_mode {
                write_stdout_line(&serde_json::to_string_pretty(&resp).unwrap_or_default());
            } else if resp.ok {
                write_stdout_line(&serde_json::to_string_pretty(&resp.data).unwrap_or_default());
            } else {
                eprintln!("Daemon Error: {}", resp.error.unwrap_or_default());
                std::process::exit(1);
            }
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
