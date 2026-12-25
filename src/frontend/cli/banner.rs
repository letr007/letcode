use std::net::{IpAddr, SocketAddr};

use crate::frontend::tui::i18n::{Language, Translator};
use crate::server::web::ServerStartup;
use anyhow::{Context, Result};
use qrcode::{QrCode, render::unicode};

pub(crate) fn print_server_banner(startup: ServerStartup<'_>, language: Language) {
    let translator = Translator::new(language);
    let mode = if startup.web_enabled { "web" } else { "serve" };
    let listening_url = format!("http://{}", startup.local_addr);
    println!(
        "{}",
        translator.t_fmt(
            "server.listening",
            &[("mode", mode), ("url", &listening_url)]
        )
    );
    if let Some(url) = startup.public_url {
        println!("{}", translator.t_fmt("server.public_url", &[("url", url)]));
    }
    if let Some(token) = startup.generated_token {
        println!(
            "{}",
            translator.t_fmt("server.token_ephemeral", &[("token", token)])
        );
    } else {
        println!("{}", translator.t("server.token_configured"));
    }
    if startup.web_enabled && !startup.has_web_assets {
        println!("{}", translator.t("server.missing_web_assets"));
    }
    if let Some(pair_url) = startup.pairing_url {
        println!(
            "\n{}",
            translator.t_fmt("server.pairing_link", &[("url", &pair_url)])
        );
        if can_show_pairing_qr(startup.local_addr, startup.public_url) {
            if let Ok(qr) = render_qr_terminal(&pair_url) {
                println!("\n{qr}");
            }
        } else if startup.public_url.is_none() && startup.local_addr.ip().is_unspecified() {
            println!("{}", translator.t("server.pairing_address_hint"));
        }
    }
    if let Some(url) = startup.browser_url {
        open_in_browser(url);
    }
}

fn can_show_pairing_qr(local_addr: SocketAddr, public_url: Option<&str>) -> bool {
    let is_device_address = |ip: IpAddr| {
        let ip = ip.to_canonical();
        !ip.is_loopback() && !ip.is_unspecified()
    };
    match public_url {
        None => is_device_address(local_addr.ip()),
        Some(url) => reqwest::Url::parse(url).is_ok_and(|url| {
            url.host_str().is_some_and(|host| {
                let host = host.trim_end_matches('.');
                if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
                    return is_device_address(ip);
                }
                host != "localhost" && !host.ends_with(".localhost")
            })
        }),
    }
}

fn render_qr_terminal(url: &str) -> Result<String> {
    let code = QrCode::new(url.as_bytes()).context("failed to encode QR code")?;
    Ok(code
        .render::<unicode::Dense1x2>()
        .dark_color(unicode::Dense1x2::Light)
        .light_color(unicode::Dense1x2::Dark)
        .quiet_zone(true)
        .build())
}

fn open_in_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
}

#[cfg(test)]
#[path = "../../../tests/internal/frontend/cli/banner/banner_tests.rs"]
mod tests;
