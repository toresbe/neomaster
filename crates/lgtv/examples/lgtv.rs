//! Try the TV by hand (and pair neomaster with it):
//!
//! ```sh
//! lgtv <host> state                  # power state and the app in front (pairs on first use)
//! lgtv <host> launch <app> [json]    # launch an app, with launch parameters
//! lgtv <host> close <app>
//! lgtv <host> off
//! lgtv <host> wake <mac> [broadcast] # Wake-on-LAN
//! ```
//!
//! The pairing is read from and saved to `$LGTV_PAIRING` (default `./lgtv.json`), in the same
//! format neomaster keeps, so copying the file pairs neomaster too.

use std::path::PathBuf;

use lgtv::client::{connect, Options, Pairing};

fn load(path: &PathBuf) -> Pairing {
    let v: serde_json::Value = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_owned);
    Pairing { client_key: s("client_key"), cert_sha256: s("cert_sha256") }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let usage = "usage: lgtv <host> state | launch <app> [json] | close <app> | off | wake <mac> [broadcast]";
    let (Some(host), Some(cmd)) = (args.first(), args.get(1)) else { return Err(usage.into()) };
    if cmd == "wake" {
        let mac = args.get(2).ok_or(usage)?.parse::<lgtv::Mac>()?;
        let bcast = args.get(3).map(|b| b.parse()).transpose()?.unwrap_or(std::net::Ipv4Addr::BROADCAST);
        lgtv::wol::wake_to(mac, bcast, host.parse().ok()).await?;
        println!("sent Wake-on-LAN for {mac} to {bcast}");
        return Ok(());
    }
    let path = PathBuf::from(std::env::var("LGTV_PAIRING").unwrap_or_else(|_| "lgtv.json".into()));
    let before = load(&path);
    let mut s = connect(&Options::new(host.as_str()), &before).await?;
    if s.pairing != before {
        let p = &s.pairing;
        std::fs::write(&path, serde_json::json!({ "client_key": p.client_key, "cert_sha256": p.cert_sha256 }).to_string())?;
        println!("pairing saved to {}", path.display());
    }
    match cmd.as_str() {
        "state" => println!("power: {:?}\nforeground: {:?}", s.power_state().await?, s.foreground_app().await?),
        "launch" => {
            let params = args.get(3).map(|j| serde_json::from_str(j)).transpose()?;
            s.launch(args.get(2).ok_or(usage)?, params).await?;
        }
        "close" => s.close(args.get(2).ok_or(usage)?).await?,
        "off" => s.turn_off().await?,
        _ => return Err(usage.into()),
    }
    Ok(())
}
