// SPDX-License-Identifier: GPL-2.0-or-later
//! `barq` — command-line barcode and QR generator, scanner and API server.
//!
//! The CLI is a thin shell over `barq-core`: every flag maps onto a field of
//! the same [`EncodeRequest`] the HTTP API and the desktop app use, so the
//! three front ends cannot drift apart.

mod args;
mod output;
mod report;

use anyhow::{Context, Result};
use args::{Cli, Command};
use barq_api::ServerConfig;
use barq_core::api::{run_decode, run_encode, DecodeRequest, EncodeRequest};
use barq_core::render::OutputFormat;
use barq_core::{DecodeOptions, Symbology};
use clap::Parser;
use std::io::{IsTerminal, Read, Write};

fn main() {
    let cli = Cli::parse();
    if let Err(e) = run(cli) {
        // The chain matters: "invalid style: unknown variant `hexagon`" is much
        // more useful than either half on its own.
        eprint!("barq: {e}");
        for cause in e.chain().skip(1) {
            eprint!(": {cause}");
        }
        eprintln!();
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Command::Encode(args) => encode(*args),
        Command::Decode(args) => decode(args),
        Command::Serve(args) => serve(args),
        Command::Formats(args) => report::formats(args.json, args.symbology),
        Command::Presets { json } => report::presets(json),
    }
}

fn encode(args: args::EncodeArgs) -> Result<()> {
    let data = args.read_data()?;
    let symbology = args.symbology;

    // Format resolution, in order of decreasing explicitness: the flag, then
    // the output file's extension, then whether we are talking to a terminal.
    let format = match args.format {
        Some(f) => f,
        None => match args.output.as_deref().and_then(output::format_from_path) {
            Some(f) => f,
            None if std::io::stdout().is_terminal() => OutputFormat::Unicode,
            None => OutputFormat::Svg,
        },
    };

    let mut req = EncodeRequest::new(data, symbology);
    req.options = args.encode_options()?;
    req.preset = args.preset;
    req.style = args.style_overrides()?;
    req.output.format = format;
    req.output.raster = args.raster_options();

    let outcome = run_encode(&req).context("could not build the symbol")?;

    if !args.quiet {
        report::warnings(&outcome.warnings);
    }

    if args.json {
        let body = serde_json::to_string_pretty(&outcome.into_response())?;
        output::write(args.output.as_deref(), body.as_bytes())?;
    } else {
        output::write(args.output.as_deref(), &outcome.rendered.bytes)?;
        if !args.quiet {
            if let Some(path) = &args.output {
                eprintln!("barq: wrote {} ({})", path.display(), format);
            }
        }
    }

    if args.serve {
        eprintln!("barq: symbol written; the API stays up until you interrupt it");
        serve(args.server_args())?;
    }
    Ok(())
}

fn decode(args: args::DecodeArgs) -> Result<()> {
    let bytes = if args.input.as_deref().map(|p| p.as_os_str()) == Some("-".as_ref())
        || args.input.is_none()
    {
        let mut buf = Vec::new();
        std::io::stdin()
            .read_to_end(&mut buf)
            .context("could not read the image from standard input")?;
        buf
    } else {
        let path = args.input.as_ref().unwrap();
        std::fs::read(path).with_context(|| format!("could not read {}", path.display()))?
    };

    let mut options = DecodeOptions {
        multiple: !args.single,
        try_harder: !args.fast,
        pure_barcode: args.pure,
        ..Default::default()
    };
    for name in &args.formats {
        options.formats.push(Symbology::parse(name)?);
    }
    if let Some(cs) = args.charset {
        options.charset = Some(cs);
    }

    let req = DecodeRequest {
        image: Some(base64_of(&bytes)),
        frame: None,
        options,
    };

    match run_decode(&req) {
        Ok(results) => {
            if args.json {
                let body = serde_json::to_string_pretty(&barq_core::api::DecodeResponse {
                    count: results.len(),
                    results,
                })?;
                println!("{body}");
            } else {
                report::decoded(&results, args.verbose);
            }
            Ok(())
        }
        // "No barcode here" is a normal answer, but scripts need to tell it
        // apart from a crash, so it exits non-zero with a clean message.
        Err(barq_core::BarqError::NotFound) => {
            if args.json {
                println!("{{\"count\":0,\"results\":[]}}");
            } else {
                eprintln!("barq: no barcode found");
            }
            std::process::exit(2);
        }
        Err(e) => Err(e.into()),
    }
}

fn base64_of(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn serve(args: args::ServeArgs) -> Result<()> {
    let config = ServerConfig {
        host: args.host,
        port: args.port,
        token: args.token.clone(),
        allowed_origins: args.allow_origin.clone(),
    };

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("could not start the async runtime")?;

    runtime.block_on(async move {
        let (addr, server) = barq_api::bind(config.clone())
            .await
            .with_context(|| format!("could not bind {}", config.addr()))?;

        eprintln!("barq: JSON API listening on http://{addr}");
        eprintln!("barq:   GET  http://{addr}/v1/capabilities");
        eprintln!("barq:   GET  http://{addr}/v1/encode?data=hello&format=png");
        eprintln!("barq:   POST http://{addr}/v1/encode   (JSON body)");
        eprintln!("barq:   POST http://{addr}/v1/decode/raw   (image body)");
        if config.token.is_some() {
            eprintln!("barq: a bearer token is required on every route except /healthz");
        }
        if !config.is_loopback() {
            eprintln!(
                "barq: WARNING — bound to {}, which is reachable from the network. \
                 Anyone who can reach this port can use the API; set --token.",
                config.host
            );
        }

        let mut out = std::io::stderr();
        let _ = out.flush();

        tokio::select! {
            r = server => r.context("the API server stopped unexpectedly"),
            _ = tokio::signal::ctrl_c() => {
                eprintln!("\nbarq: shutting down");
                Ok(())
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use args::Cli;
    use clap::Parser;

    fn parse(args: &[&str]) -> Cli {
        Cli::try_parse_from(std::iter::once("barq").chain(args.iter().copied()))
            .unwrap_or_else(|e| panic!("failed to parse {args:?}: {e}"))
    }

    #[test]
    fn encode_defaults_to_a_qr_code() {
        let cli = parse(&["encode", "hello"]);
        match cli.command {
            Command::Encode(a) => {
                assert_eq!(a.symbology, Symbology::Qr);
                assert_eq!(a.read_data().unwrap(), "hello");
            }
            _ => panic!("wrong subcommand"),
        }
    }

    #[test]
    fn symbology_accepts_slugs_and_aliases() {
        for name in ["ean13", "EAN-13", "gtin13"] {
            let cli = parse(&["encode", "5901234123457", "-s", name]);
            match cli.command {
                Command::Encode(a) => assert_eq!(a.symbology, Symbology::Ean13),
                _ => panic!(),
            }
        }
    }

    #[test]
    fn an_unknown_symbology_is_rejected_at_parse_time() {
        let err = Cli::try_parse_from(["barq", "encode", "x", "-s", "nope"]).unwrap_err();
        assert!(err.to_string().contains("unknown symbology"), "{err}");
    }

    #[test]
    fn serve_defaults_to_loopback_on_the_documented_port() {
        let cli = parse(&["serve"]);
        match cli.command {
            Command::Serve(a) => {
                assert!(a.host.is_loopback());
                assert_eq!(a.port, barq_api::DEFAULT_PORT);
            }
            _ => panic!(),
        }
    }
}
