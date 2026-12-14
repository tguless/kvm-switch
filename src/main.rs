use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Parser, Subcommand};
use ddc_hi::{Ddc, Display};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::thread::sleep;
use std::time::{Duration, Instant};

const VCP_INPUT_SOURCE: u8 = 0x60;

mod selection;
use selection::{MonitorFilter, MonitorInfo, saved_filter, select_indices};

#[derive(Args, Default)]
struct SelectionArgs {
    /// Zero-based index from `list` (may change after reconnecting displays)
    #[arg(long = "display", global = true, conflicts_with = "all")]
    index: Option<usize>,
    /// Exact backend ID from `list`; duplicate IDs still require --display or --all
    #[arg(long, global = true)]
    id: Option<String>,
    /// Exact model name (not the ID); unavailable when list reports model=?
    #[arg(long, global = true)]
    model_name: Option<String>,
    /// Select all matching displays; attempts every selected display even if one fails
    #[arg(long, global = true)]
    all: bool,
}

impl SelectionArgs {
    fn explicit(&self) -> bool {
        self.index.is_some() || self.id.is_some() || self.model_name.is_some() || self.all
    }

    fn filter(&self) -> MonitorFilter {
        MonitorFilter {
            index: self.index,
            id: self.id.clone(),
            model_name: self.model_name.clone(),
            all: self.all,
        }
    }
}

#[derive(Parser)]
#[command(version, about = "Switch monitor input via DDC/CI")]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,

    #[arg(long, help = "Override config path")]
    config: Option<PathBuf>,

    #[command(flatten)]
    selection: SelectionArgs,

    /// Show selected displays and target input without sending a switch command
    #[arg(long, global = true)]
    dry_run: bool,
}

#[derive(Subcommand)]
enum Cmd {
    Switch,
    List,
    Get,
    Set {
        #[arg(value_parser = parse_hex_u16)]
        value: u16,
    },
    /// Interactive setup — detects the other computer's input by watching for an OSD switch
    Setup {
        /// Overwrite an existing config without prompting
        #[arg(long)]
        force: bool,
        /// Max seconds to wait for the input change after the prompt
        #[arg(long, default_value_t = 60)]
        timeout: u64,
    },
    /// Self-update from the latest GitHub release
    Update {
        /// Only check for a newer version; don't install
        #[arg(long)]
        check: bool,
        /// Skip the confirmation prompt
        #[arg(short = 'y', long = "yes")]
        no_confirm: bool,
    },
}

fn parse_hex_u16(s: &str) -> Result<u16, String> {
    let s = s.trim_start_matches("0x").trim_start_matches("0X");
    u16::from_str_radix(s, 16).map_err(|e| format!("not a hex u16: {e}"))
}

#[derive(Deserialize, Serialize)]
struct Config {
    target_input: u16,
    monitor: Option<MonitorFilter>,
}

fn default_config_path() -> Result<PathBuf> {
    let dirs = directories::ProjectDirs::from("", "", "kvm-switch")
        .ok_or_else(|| anyhow!("could not determine config dir"))?;
    Ok(dirs.config_dir().join("config.toml"))
}

fn load_config(path: &PathBuf) -> Result<Config> {
    let raw =
        fs::read_to_string(path).with_context(|| format!("reading config {}", path.display()))?;
    toml::from_str(&raw).with_context(|| format!("parsing config {}", path.display()))
}

fn monitor_info(displays: &[Display]) -> Vec<MonitorInfo> {
    displays
        .iter()
        .map(|display| MonitorInfo {
            id: display.info.id.clone(),
            model_name: display.info.model_name.clone(),
        })
        .collect()
}

fn selected_displays(filter: &MonitorFilter) -> Result<Vec<(usize, Display)>> {
    let displays = Display::enumerate();
    let indices = select_indices(&monitor_info(&displays), filter)?;
    Ok(displays
        .into_iter()
        .enumerate()
        .filter(|(index, _)| indices.contains(index))
        .collect())
}

fn optional_filter(
    path: &PathBuf,
    explicit_path: bool,
    args: &SelectionArgs,
) -> Result<MonitorFilter> {
    // Explicit command-line selection replaces (rather than narrows) saved selection.
    // This also lets users recover from old setup files containing "(unknown)".
    if args.explicit() {
        return Ok(args.filter());
    }
    if !path.exists() && !explicit_path {
        return Ok(MonitorFilter::default());
    }
    Ok(load_config(path)?.monitor.unwrap_or_default())
}

fn cmd_list() -> Result<()> {
    let displays: Vec<Display> = Display::enumerate().into_iter().collect();
    if displays.is_empty() {
        println!("no displays detected");
        return Ok(());
    }
    for (index, d) in displays.into_iter().enumerate() {
        println!(
            "[{index}] backend={:?} id={:?} mfg={} model={}",
            d.info.backend,
            d.info.id,
            d.info.manufacturer_id.as_deref().unwrap_or("?"),
            d.info.model_name.as_deref().unwrap_or("?"),
        );
    }
    Ok(())
}

fn for_each_selected(
    filter: &MonitorFilter,
    mut operation: impl FnMut(usize, &mut Display) -> Result<()>,
) -> Result<()> {
    let mut failures = Vec::new();
    // Snapshot the selection before switching: USB/video paths can disappear after a write.
    for (index, mut display) in selected_displays(filter)? {
        if let Err(error) = operation(index, &mut display) {
            failures.push(format!(
                "display [{index}] id={:?}: {error:#}",
                display.info.id
            ));
        }
    }
    if !failures.is_empty() {
        bail!(
            "{} display operation(s) failed:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }
    Ok(())
}

fn cmd_get(filter: &MonitorFilter) -> Result<()> {
    for_each_selected(filter, |index, display| {
        let v = display
            .handle
            .get_vcp_feature(VCP_INPUT_SOURCE)
            .context("reading VCP 0x60")?;
        println!(
            "[{index}] id={:?} VCP 0x60 = 0x{:02x}",
            display.info.id,
            v.value()
        );
        Ok(())
    })
}

fn cmd_set(value: u16, filter: &MonitorFilter, dry_run: bool) -> Result<()> {
    for_each_selected(filter, |index, display| {
        if dry_run {
            println!(
                "[{index}] id={:?} would set VCP 0x60 = 0x{value:02x}",
                display.info.id
            );
            return Ok(());
        }
        display
            .handle
            .set_vcp_feature(VCP_INPUT_SOURCE, value)
            .with_context(|| format!("setting VCP 0x60 = 0x{value:02x}"))?;
        println!(
            "[{index}] id={:?} sent VCP 0x60 = 0x{value:02x} (verify picture, USB and audio)",
            display.info.id
        );
        Ok(())
    })
}

fn prompt(question: &str) -> Result<String> {
    print!("{question}");
    io::stdout().flush()?;
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    Ok(input.trim().to_string())
}

fn cmd_setup(
    force: bool,
    timeout_secs: u64,
    config_path: PathBuf,
    args: &SelectionArgs,
) -> Result<()> {
    if args.all {
        bail!("setup configures one display at a time; use --display INDEX, not --all");
    }
    if config_path.exists() && !force {
        let answer = prompt(&format!(
            "Config {} already exists. Overwrite? [y/N] ",
            config_path.display()
        ))?;
        if !matches!(answer.to_lowercase().as_str(), "y" | "yes") {
            bail!("aborted — config not written");
        }
    }

    let displays: Vec<Display> = Display::enumerate().into_iter().collect();
    if displays.is_empty() {
        bail!(
            "no DDC/CI displays detected. On Linux you need read/write access \
             to /dev/i2c-* — see https://github.com/jensenbox/kvm-switch#install"
        );
    }

    let infos = monitor_info(&displays);
    let index = if args.explicit() {
        select_indices(&infos, &args.filter())?[0]
    } else if displays.len() == 1 {
        0
    } else {
        println!("Multiple displays detected:");
        for (i, d) in displays.iter().enumerate() {
            println!(
                "  [{i}] {} (mfg={}, id={})",
                d.info.model_name.as_deref().unwrap_or("?"),
                d.info.manufacturer_id.as_deref().unwrap_or("?"),
                d.info.id,
            );
        }
        let answer = prompt("Pick the monitor with the KVM by number: ")?;
        let idx: usize = answer.parse().context("not a number")?;
        if idx >= displays.len() {
            bail!("no display at index {idx}");
        }
        idx
    };
    let filter = saved_filter(&infos, index);
    if filter.index.is_some() {
        eprintln!(
            "Display IDs are empty or duplicated; saving index {index}. Re-run list after reconnecting displays."
        );
    }
    let mut display = displays.into_iter().nth(index).unwrap();
    println!("Using display [{index}]: {}", display.info.id);
    let initial = display
        .handle
        .get_vcp_feature(VCP_INPUT_SOURCE)
        .context("reading current input source")?;
    let local_value = initial.value();
    println!("Current input (this machine): 0x{local_value:02x}");
    println!();
    println!(
        "Now switch the monitor to the OTHER computer using the OSD joystick. \
         You don't need to switch back — this script will detect the change \
         and write the config silently. Re-run from the other machine to \
         configure the reverse direction."
    );
    println!();
    print!("Waiting up to {timeout_secs}s for the input to change");
    io::stdout().flush().ok();

    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let mut target_value: Option<u16> = None;
    while Instant::now() < deadline {
        sleep(Duration::from_millis(500));
        match display.handle.get_vcp_feature(VCP_INPUT_SOURCE) {
            Ok(v) if v.value() != local_value => {
                target_value = Some(v.value());
                break;
            }
            _ => {
                print!(".");
                io::stdout().flush().ok();
            }
        }
    }
    println!();

    let target_value = target_value
        .ok_or_else(|| anyhow!("timed out — no input change detected within {timeout_secs}s"))?;
    println!("Detected other input: 0x{target_value:02x}");

    let body = toml::to_string_pretty(&Config {
        target_input: target_value,
        monitor: Some(filter),
    })
    .context("serializing config")?;

    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    fs::write(&config_path, body).with_context(|| format!("writing {}", config_path.display()))?;
    println!();
    println!("Wrote {}", config_path.display());
    println!();
    println!("Test: run `kvm-switch` on this machine — the monitor flips to 0x{target_value:02x}.");
    println!("Then run `kvm-switch setup` on the OTHER machine to set up the reverse.");
    Ok(())
}

fn cmd_update(check_only: bool, no_confirm: bool) -> Result<()> {
    let current = env!("CARGO_PKG_VERSION");
    println!("kvm-switch v{current}");

    if let Ok(exe) = std::env::current_exe() {
        let p = exe.to_string_lossy();
        if p.contains("/Cellar/") || p.contains("/opt/homebrew/") || p.contains("/linuxbrew/") {
            eprintln!(
                "warning: this binary lives at {p} — that looks like a Homebrew install.\n\
                For the enhanced fork, install from tguless/kvm-switch; the upstream Homebrew tap does not contain these changes."
            );
        }
    }

    let builder = self_update::backends::github::Update::configure()
        .repo_owner("tguless")
        .repo_name("kvm-switch")
        .bin_name("kvm-switch")
        .show_download_progress(true)
        .current_version(current)
        .no_confirm(no_confirm)
        .build()
        .context("configuring self_update")?;

    if check_only {
        let release = builder
            .get_latest_release()
            .context("fetching latest release")?;
        println!("Latest release: v{}", release.version);
        let newer =
            self_update::version::bump_is_compatible(current, &release.version).unwrap_or(false);
        if newer {
            println!(
                "An update is available — run `kvm-switch update` (or `-y` to skip the prompt) to install."
            );
        } else if release.version == current {
            println!("Up to date.");
        } else {
            println!("You're ahead of the latest release (running a dev or pre-release build).");
        }
        return Ok(());
    }

    let status = builder.update().context("running self-update")?;
    match status {
        self_update::Status::UpToDate(v) => println!("Already on the latest version (v{v})."),
        self_update::Status::Updated(v) => println!("Updated to v{v}."),
    }
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    if cli.dry_run && !matches!(cli.cmd, None | Some(Cmd::Switch) | Some(Cmd::Set { .. })) {
        bail!("--dry-run is supported only for set and switch");
    }

    match cli.cmd {
        Some(Cmd::List) => cmd_list(),
        Some(Cmd::Get) => {
            let explicit_path = cli.config.is_some();
            let path = cli.config.map_or_else(default_config_path, Ok)?;
            cmd_get(&optional_filter(&path, explicit_path, &cli.selection)?)
        }
        Some(Cmd::Set { value }) => {
            let explicit_path = cli.config.is_some();
            let path = cli.config.map_or_else(default_config_path, Ok)?;
            cmd_set(
                value,
                &optional_filter(&path, explicit_path, &cli.selection)?,
                cli.dry_run,
            )
        }
        Some(Cmd::Setup { force, timeout }) => {
            let path = cli.config.map_or_else(default_config_path, Ok)?;
            cmd_setup(force, timeout, path, &cli.selection)
        }
        Some(Cmd::Update { check, no_confirm }) => cmd_update(check, no_confirm),
        None | Some(Cmd::Switch) => {
            let path = cli.config.map_or_else(default_config_path, Ok)?;
            let cfg = load_config(&path)?;
            let filter = if cli.selection.explicit() {
                cli.selection.filter()
            } else {
                cfg.monitor.unwrap_or_default()
            };
            cmd_set(cfg.target_input, &filter, cli.dry_run)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selectors_work_before_or_after_the_subcommand() {
        for args in [
            vec!["kvm-switch", "--display", "1", "set", "0x0f"],
            vec!["kvm-switch", "set", "0x0f", "--display", "1"],
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            assert_eq!(cli.selection.index, Some(1));
            assert!(matches!(cli.cmd, Some(Cmd::Set { value: 15 })));
        }
        let cli = Cli::try_parse_from(["kvm-switch", "--all", "--dry-run", "set", "0x10"]).unwrap();
        assert!(cli.selection.all && cli.dry_run);
        assert!(Cli::try_parse_from(["kvm-switch", "--display", "0", "--all", "get"]).is_err());
    }

    #[test]
    fn explicit_selection_bypasses_saved_unknown_model() {
        // An explicit selector must not read a stale or missing config at all.
        let args = SelectionArgs {
            index: Some(1),
            ..Default::default()
        };
        let path = PathBuf::from("a-config-that-does-not-exist.toml");
        assert_eq!(optional_filter(&path, true, &args).unwrap().index, Some(1));
        assert!(optional_filter(&path, true, &SelectionArgs::default()).is_err());
    }

    #[test]
    fn legacy_and_new_config_formats_round_trip() {
        let legacy: Config =
            toml::from_str("target_input = 0x0f\n[monitor]\nmodel_name = 'M32U'\n").unwrap();
        assert_eq!(legacy.monitor.unwrap().model_name.as_deref(), Some("M32U"));
        let config = Config {
            target_input: 15,
            monitor: Some(MonitorFilter {
                all: true,
                ..Default::default()
            }),
        };
        let encoded = toml::to_string_pretty(&config).unwrap();
        let decoded: Config = toml::from_str(&encoded).unwrap();
        assert_eq!(decoded.target_input, 15);
        assert!(decoded.monitor.unwrap().all);
        // A typo must not silently discard the intended selection.
        assert!(toml::from_str::<Config>("target_input = 15\n[monitor]\ndisplay = 1").is_err());
    }
}
