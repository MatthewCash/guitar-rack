use std::{
    collections::HashMap,
    fs::OpenOptions,
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use anyhow::{Context, Result, anyhow};
use guitar_rack::{
    protocol::{Command, Message, MidiBinding, MidiMode, MidiTarget},
    state::RackState,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    net::{UnixListener, UnixStream},
    process::{Child, ChildStdin, ChildStdout, Command as ProcessCommand},
    signal::unix::{SignalKind, signal},
    sync::{broadcast, mpsc, watch},
    time::{Instant, Sleep, sleep, timeout},
};

const LOCK_EXCLUSIVE: i32 = 2;
const LOCK_NONBLOCKING: i32 = 4;
const READY_LINE: &str = "guitar-rack-dsp-ready";

unsafe extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
}

struct DspProcess {
    child: Child,
    stdin: ChildStdin,
    detail: String,
}

impl DspProcess {
    async fn start(
        messages: mpsc::UnboundedSender<Message>,
        bank: &str,
        preset: &str,
    ) -> Result<Self> {
        let executable = required_env("GUITAR_RACK_DSP")?;
        let instance =
            std::env::var("GUITAR_RACK_INSTANCE").unwrap_or_else(|_| "guitar-rack-dsp".into());
        let preset_dir = std::env::var_os("GUITAR_RACK_PRESET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join(".config/guitarix/banks"));

        let mut child = ProcessCommand::new(&executable)
            .arg("--bank")
            .arg(bank)
            .arg("--preset")
            .arg(preset)
            .arg("--preset-dir")
            .arg(&preset_dir)
            .arg("--instance")
            .arg(&instance)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("failed to start {executable}"))?;

        let stdin = child.stdin.take().context("DSP child has no stdin")?;
        let stdout = child.stdout.take().context("DSP child has no stdout")?;
        let stderr = child.stderr.take().context("DSP child has no stderr")?;
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                log::info!("dsp: {line}");
            }
        });

        let mut stdout = BufReader::new(stdout).lines();
        let ready = timeout(Duration::from_secs(20), wait_for_ready(&mut stdout)).await;
        match ready {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                stop_child(&mut child).await;
                return Err(error);
            }
            Err(_) => {
                stop_child(&mut child).await;
                return Err(anyhow!("DSP did not become ready within 20 seconds"));
            }
        }
        tokio::spawn(async move {
            while let Ok(Some(line)) = stdout.next_line().await {
                match serde_json::from_str(&line) {
                    Ok(message) => {
                        let _ = messages.send(message);
                    }
                    Err(error) => log::warn!("invalid DSP message ({error}): {line}"),
                }
            }
        });

        log::info!(
            "DSP ready: bank={bank:?}, preset={preset:?}, preset_dir={}",
            preset_dir.display()
        );
        Ok(Self {
            child,
            stdin,
            detail: format!("Guitarix DSP: {bank}/{preset}"),
        })
    }

    async fn send(&mut self, command: &Command) -> Result<()> {
        log::debug!("sending DSP command: {command:?}");
        self.stdin
            .write_all(serde_json::to_string(command)?.as_bytes())
            .await?;
        self.stdin.write_all(b"\n").await?;
        self.stdin.flush().await?;
        Ok(())
    }

    async fn wait(&mut self) -> Result<std::process::ExitStatus> {
        self.child
            .wait()
            .await
            .context("failed to wait for DSP child")
    }

    async fn stop(&mut self) {
        stop_child(&mut self.child).await;
    }
}

async fn wait_for_ready(lines: &mut Lines<BufReader<ChildStdout>>) -> Result<()> {
    while let Some(line) = lines.next_line().await? {
        if line == READY_LINE {
            return Ok(());
        }
        log::info!("dsp: {line}");
    }
    Err(anyhow!("DSP exited before reporting readiness"))
}

async fn stop_child(child: &mut Child) {
    if let Some(pid) = child.id() {
        unsafe {
            libc::kill(pid as i32, libc::SIGTERM);
        }
    }
    if timeout(Duration::from_secs(3), child.wait()).await.is_err() {
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
}

fn required_env(name: &str) -> Result<String> {
    std::env::var(name).with_context(|| format!("{name} is not configured"))
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

fn socket_path() -> PathBuf {
    std::env::var_os("GUITAR_RACK_RUNTIME_DIR")
        .or_else(|| std::env::var_os("XDG_RUNTIME_DIR"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("guitar-rack/control.sock")
}

fn midi_path() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"))
        .join("guitar-rack/midi.json")
}

async fn save_midi(path: &Path, bindings: &[MidiBinding]) -> Result<()> {
    tokio::fs::create_dir_all(path.parent().context("MIDI file has no parent")?).await?;
    let temporary = path.with_extension("json.tmp");
    tokio::fs::write(&temporary, serde_json::to_vec_pretty(bindings)?).await?;
    tokio::fs::rename(temporary, path).await?;
    Ok(())
}

fn bind_midi(
    bindings: &mut Vec<MidiBinding>,
    channel: u8,
    cc: u8,
    target: MidiTarget,
    mode: MidiMode,
) {
    bindings.retain(|binding| {
        binding.target != target && (binding.channel, binding.cc) != (channel, cc)
    });
    bindings.push(MidiBinding {
        channel,
        cc,
        target,
        mode,
    });
}

fn midi_command(target: &MidiTarget, value: u8, state: &RackState) -> Option<Command> {
    mapped_midi_command(target, value, state, None)
}

fn relative_steps(mode: MidiMode, value: u8, previous: &mut Option<u8>) -> Option<f32> {
    if mode == MidiMode::Relative && previous.is_none() && value <= 1 {
        return Some(if value == 0 { -1.0 } else { 1.0 });
    }
    // A saved position-based binding needs a fresh baseline after reconnect.
    // Also recognize a position-based knob first learned at one of its endpoints.
    let delta = i16::from(value) - i16::from(previous.replace(value)?);
    (delta != 0).then_some(f32::from(delta))
}

fn mapped_midi_command(
    target: &MidiTarget,
    value: u8,
    state: &RackState,
    steps: Option<f32>,
) -> Option<Command> {
    if value > 127 {
        return None;
    }
    let relative = steps.is_some();
    let direction = steps.unwrap_or_default();
    let position = f32::from(value) / 127.0;
    Some(match target {
        MidiTarget::Master => Command::SetMasterVolume {
            // Match the cubic master slider, but cap hardware control at unity.
            value: if relative {
                direction
            } else if value == 0 {
                -200.0
            } else {
                60.0 * position.log10()
            },
            report: true,
            relative,
        },
        MidiTarget::Parameter { id, symbol } => {
            let plugin = state.plugins.iter().find(|plugin| &plugin.id == id)?;
            let parameter = plugin
                .parameters
                .iter()
                .find(|parameter| &parameter.symbol == symbol)?;
            Command::SetParameter {
                id: id.clone(),
                index: parameter.index,
                value: if relative {
                    direction
                } else if parameter.hints & 1 != 0 {
                    if value >= 64 {
                        parameter.maximum
                    } else {
                        parameter.minimum
                    }
                } else {
                    parameter.minimum + position * (parameter.maximum - parameter.minimum)
                },
                report: true,
                relative,
            }
        }
        MidiTarget::Bypass { id } => {
            state
                .plugins
                .iter()
                .find(|plugin| &plugin.id == id && !plugin.fixed)?;
            Command::SetBypass {
                id: id.clone(),
                bypassed: if relative {
                    direction < 0.0
                } else {
                    value < 64
                },
            }
        }
    })
}

async fn update_midi(
    path: &Path,
    bindings: &mut Vec<MidiBinding>,
    updated: Vec<MidiBinding>,
    events: &broadcast::Sender<Message>,
) {
    match save_midi(path, &updated).await {
        Ok(()) => *bindings = updated,
        Err(error) => {
            let _ = events.send(Message::Error {
                message: format!("Could not save MIDI assignments: {error}"),
            });
        }
    }
}

async fn serve_client(
    stream: UnixStream,
    commands: mpsc::UnboundedSender<Command>,
    mut snapshot: watch::Receiver<Option<Message>>,
    mut status: watch::Receiver<Message>,
    mut midi: watch::Receiver<Message>,
    mut events: broadcast::Receiver<Message>,
) -> Result<()> {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    let initial_snapshot = { snapshot.borrow_and_update().clone() };
    if let Some(initial) = initial_snapshot {
        write_message(&mut writer, &initial).await?;
    }
    let initial_status = { status.borrow_and_update().clone() };
    write_message(&mut writer, &initial_status).await?;
    let initial_midi = { midi.borrow_and_update().clone() };
    write_message(&mut writer, &initial_midi).await?;
    loop {
        tokio::select! {
            line = lines.next_line() => match line? {
                Some(line) => match serde_json::from_str(&line) {
                    Ok(command) => { let _ = commands.send(command); }
                    Err(error) => {
                        let message = Message::Error { message: error.to_string() };
                        write_message(&mut writer, &message).await?;
                    }
                },
                None => return Ok(()),
            },
            changed = snapshot.changed() => {
                changed?;
                let message = { snapshot.borrow_and_update().clone() };
                if let Some(message) = message {
                    write_message(&mut writer, &message).await?;
                }
            }
            changed = status.changed() => {
                changed?;
                let message = { status.borrow_and_update().clone() };
                write_message(&mut writer, &message).await?;
            }
            changed = midi.changed() => {
                changed?;
                let message = { midi.borrow_and_update().clone() };
                write_message(&mut writer, &message).await?;
            }
            event = events.recv() => match event {
                Ok(message) => write_message(&mut writer, &message).await?,
                Err(broadcast::error::RecvError::Lagged(_)) => {},
                Err(broadcast::error::RecvError::Closed) => return Ok(()),
            }
        }
    }
}

async fn write_message(
    writer: &mut tokio::net::unix::OwnedWriteHalf,
    message: &Message,
) -> Result<()> {
    writer
        .write_all(serde_json::to_string(message)?.as_bytes())
        .await?;
    writer.write_all(b"\n").await?;
    Ok(())
}

fn status(status: &str, detail: impl Into<String>) -> Message {
    Message::Status {
        status: status.into(),
        detail: detail.into(),
    }
}

fn reset_retry(retry: &mut std::pin::Pin<&mut Sleep>, delay: Duration) {
    retry.as_mut().reset(Instant::now() + delay);
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let path = socket_path();
    tokio::fs::create_dir_all(path.parent().context("control socket has no parent")?).await?;
    let instance_lock = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path.with_extension("lock"))?;
    anyhow::ensure!(
        unsafe { flock(instance_lock.as_raw_fd(), LOCK_EXCLUSIVE | LOCK_NONBLOCKING) } == 0,
        "another Guitar Rack engine is already running"
    );
    if tokio::fs::try_exists(&path).await? {
        tokio::fs::remove_file(&path).await?;
    }

    let listener = UnixListener::bind(&path)?;
    let (command_sender, mut command_receiver) = mpsc::unbounded_channel();
    let (dsp_message_sender, mut dsp_message_receiver) = mpsc::unbounded_channel();
    let (snapshot_sender, snapshot_receiver) = watch::channel(None);
    let (status_sender, status_receiver) =
        watch::channel(status("recovering", "Starting Guitarix DSP"));
    let (event_sender, _) = broadcast::channel(64);
    let midi_path = midi_path();
    let mut bindings: Vec<MidiBinding> = match tokio::fs::read(&midi_path).await {
        Ok(data) => serde_json::from_slice(&data).unwrap_or_else(|error| {
            log::warn!("Could not parse {}: {error}", midi_path.display());
            Vec::new()
        }),
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                log::warn!("Could not read {}: {error}", midi_path.display());
            }
            Vec::new()
        }
    };
    let mut learning = None;
    let mut midi_positions = HashMap::<(u8, u8), Option<u8>>::new();
    let (midi_sender, midi_receiver) = watch::channel(Message::MidiSettings {
        bindings: bindings.clone(),
        learning: None,
    });
    let learn_timeout = sleep(Duration::ZERO);
    tokio::pin!(learn_timeout);
    let mut midi_ready = false;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut child: Option<DspProcess> = None;
    let mut selected_bank = std::env::var("GUITAR_RACK_BANK").unwrap_or_else(|_| "my stuff".into());
    let mut selected_preset = std::env::var("GUITAR_RACK_PRESET").unwrap_or_else(|_| "main".into());
    let retry = sleep(Duration::ZERO);
    tokio::pin!(retry);

    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                tokio::spawn(serve_client(
                    stream,
                    command_sender.clone(),
                    snapshot_receiver.clone(),
                    status_receiver.clone(),
                    midi_receiver.clone(),
                    event_sender.subscribe(),
                ));
            }
            _ = &mut retry, if child.is_none() => {
                match DspProcess::start(
                    dsp_message_sender.clone(),
                    &selected_bank,
                    &selected_preset,
                ).await {
                    Ok(process) => {
                        let detail = process.detail.clone();
                        child = Some(process);
                        status_sender.send_replace(status("online", detail));
                    }
                    Err(error) => {
                        log::warn!("DSP recovery failed: {error:#}");
                        status_sender.send_replace(status("recovering", format!("DSP restart: {error}")));
                        reset_retry(&mut retry, Duration::from_secs(1));
                    }
                }
            }
            result = async { child.as_mut().expect("guarded by select condition").wait().await }, if child.is_some() => {
                let detail = match result {
                    Ok(exit) => format!("DSP exited with {exit}; restarting"),
                    Err(error) => format!("DSP wait failed: {error}; restarting"),
                };
                log::warn!("{detail}");
                child = None;
                midi_ready = false;
                midi_positions.clear();
                learning = None;
                midi_sender.send_replace(Message::MidiSettings { bindings: bindings.clone(), learning: None });
                status_sender.send_replace(status("recovering", detail));
                let _ = event_sender.send(Message::Tuner { frequency: 0.0 });
                reset_retry(&mut retry, Duration::from_secs(1));
            }
            Some(command) = command_receiver.recv() => {
                match command {
                    command @ (Command::LearnMidi { .. } | Command::LearnRelativeMidi { .. }) if midi_ready => {
                        let (target, mode) = match command {
                            Command::LearnMidi { target } => (target, MidiMode::Absolute),
                            Command::LearnRelativeMidi { target } => (target, MidiMode::Relative),
                            _ => unreachable!(),
                        };
                        let valid = match snapshot_receiver.borrow().as_ref() {
                            Some(Message::Snapshot { state, .. }) => midi_command(&target, 0, state).is_some(),
                            _ => false,
                        };
                        if valid {
                            learning = Some((target, mode));
                            reset_retry(&mut learn_timeout, Duration::from_secs(15));
                        } else {
                            let _ = event_sender.send(Message::Error { message: "MIDI Learn target is not in the current rack".into() });
                        }
                    }
                    Command::LearnMidi { .. } | Command::LearnRelativeMidi { .. } => {
                        let _ = event_sender.send(Message::Error { message: "MIDI Learn requires the Guitarix DSP to be online".into() });
                    }
                    Command::CancelMidiLearn => learning = None,
                    Command::ForgetMidi { target } => {
                        let mut updated = bindings.clone();
                        updated.retain(|binding| binding.target != target);
                        if updated.len() != bindings.len() {
                            update_midi(&midi_path, &mut bindings, updated, &event_sender).await;
                        }
                        if learning.as_ref().is_some_and(|(t, _)| t == &target) { learning = None; }
                    }
                    command @ (Command::GetState
                        | Command::SetParameter { .. }
                        | Command::SetBypass { .. }
                        | Command::SetMasterVolume { .. }
                        | Command::SetPreset { .. }) => {
                        if let Some(process) = child.as_mut() {
                            if let Err(error) = process.send(&command).await {
                                let _ = event_sender.send(Message::Error { message: error.to_string() });
                            } else if let Command::SetPreset { bank, preset } = command {
                                process.detail = format!("Guitarix DSP: {bank}/{preset}");
                                selected_bank = bank;
                                selected_preset = preset;
                            }
                        } else {
                            let _ = event_sender.send(Message::Error { message: "The Guitarix DSP is recovering".into() });
                        }
                        continue;
                    }
                    _ => {
                        let _ = event_sender.send(Message::Error {
                            message: "The loaded Guitarix preset owns rack structure; add, remove, move, save, and native UI are unavailable".into(),
                        });
                        continue;
                    }
                }
                midi_sender.send_replace(Message::MidiSettings { bindings: bindings.clone(), learning: learning.as_ref().map(|(target, _)| target.clone()) });
            }
            _ = &mut learn_timeout, if learning.is_some() => {
                learning = None;
                midi_sender.send_replace(Message::MidiSettings { bindings: bindings.clone(), learning: None });
                let _ = event_sender.send(Message::Error {
                    message: "MIDI Learn timed out. Check the controller's connection to the rack's MIDI input.".into(),
                });
            }
            Some(message) = dsp_message_receiver.recv() => {
                match message {
                    message @ Message::Snapshot { .. } => {
                        midi_ready = child.is_some();
                        snapshot_sender.send_replace(Some(message));
                    }
                    Message::MidiCc { channel, cc, value } => {
                        if !midi_ready || !(1..=16).contains(&channel) || cc == 0
                            || cc == 32 || cc >= 120 || value > 127 { continue; }
                        if let Some((target, mode)) = learning.take() {
                            let mode = if mode == MidiMode::Relative && value > 1 {
                                MidiMode::RelativeFromAbsolute
                            } else {
                                mode
                            };
                            let mut updated = bindings.clone();
                            bind_midi(&mut updated, channel, cc, target, mode);
                            update_midi(&midi_path, &mut bindings, updated, &event_sender).await;
                            midi_positions.remove(&(channel, cc));
                            if mode == MidiMode::RelativeFromAbsolute {
                                midi_positions.insert((channel, cc), Some(value));
                            }
                            midi_sender.send_replace(Message::MidiSettings { bindings: bindings.clone(), learning: None });
                            // The first event is used only for learning.
                            continue;
                        }
                        let Some(binding) = bindings.iter().find(|b| (b.channel, b.cc) == (channel, cc)) else { continue; };
                        let steps = if binding.mode == MidiMode::Absolute {
                            None
                        } else {
                            let Some(steps) = relative_steps(binding.mode, value, midi_positions.entry((channel, cc)).or_default()) else { continue; };
                            Some(steps)
                        };
                        let command = match snapshot_receiver.borrow().as_ref() {
                            Some(Message::Snapshot { state, .. }) => mapped_midi_command(&binding.target, value, state, steps),
                            _ => None,
                        };
                        if let (Some(process), Some(command)) = (child.as_mut(), command) {
                            if let Err(error) = process.send(&command).await {
                                let _ = event_sender.send(Message::Error { message: error.to_string() });
                            }
                        }
                    }
                    message @ (Message::MasterVolume { .. } | Message::ParameterValue { .. }) => {
                        // Cache the latest value for newly connected clients without rebuilding
                        // the rack for clients already receiving incremental updates.
                        snapshot_sender.send_if_modified(|snapshot| {
                            if let Some(Message::Snapshot { state, .. }) = snapshot {
                                match &message {
                                    Message::MasterVolume { value } => state.master_volume_db = *value,
                                    Message::ParameterValue { id, index, value } => {
                                        if let Some(parameter) = state.plugins.iter_mut()
                                            .find(|plugin| &plugin.id == id)
                                            .and_then(|plugin| plugin.parameters.iter_mut().find(|p| p.index == *index))
                                        {
                                            parameter.value = *value;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            false
                        });
                        let _ = event_sender.send(message);
                    }
                    message @ Message::Status { .. } => {
                        status_sender.send_replace(message);
                    }
                    message => {
                        let _ = event_sender.send(message);
                    }
                }
            }
            _ = tokio::signal::ctrl_c() => break,
            _ = terminate.recv() => break,
        }
    }

    if let Some(mut process) = child {
        process.stop().await;
    }
    let _ = tokio::fs::remove_file(path).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use guitar_rack::state::{Parameter, PluginState};

    #[test]
    fn midi_assignment_is_unique_by_target_and_channel_cc_pair() {
        let mut bindings = Vec::new();
        let bypass = MidiTarget::Bypass { id: "delay".into() };
        bind_midi(&mut bindings, 1, 7, MidiTarget::Master, MidiMode::Absolute);
        bind_midi(&mut bindings, 2, 7, bypass.clone(), MidiMode::Absolute);
        assert_eq!(bindings.len(), 2);
        bind_midi(&mut bindings, 2, 7, MidiTarget::Master, MidiMode::Relative);
        assert_eq!(bindings.len(), 1);

        let json = serde_json::to_vec(&bindings).unwrap();
        let saved: Vec<MidiBinding> = serde_json::from_slice(&json).unwrap();
        assert_eq!((saved[0].channel, saved[0].cc), (2, 7));
        assert_eq!(saved[0].target, MidiTarget::Master);
        assert_eq!(saved[0].mode, MidiMode::Relative);
    }

    #[test]
    fn relearning_a_target_replaces_its_old_knob() {
        let mut bindings = Vec::new();
        let bypass = MidiTarget::Bypass { id: "delay".into() };
        bind_midi(&mut bindings, 1, 24, MidiTarget::Master, MidiMode::Absolute);
        bind_midi(&mut bindings, 1, 25, bypass.clone(), MidiMode::Absolute);
        bind_midi(&mut bindings, 1, 20, MidiTarget::Master, MidiMode::Relative);
        assert_eq!(bindings.len(), 2);
        assert_eq!(bindings[0].target, bypass);
        assert_eq!((bindings[1].cc, bindings[1].mode), (20, MidiMode::Relative));
    }

    #[test]
    fn master_cc_ranges_from_mute_to_unity() {
        let state = RackState::empty();
        for (cc, expected) in [(0, -200.0), (64, -17.857), (127, 0.0)] {
            let Some(Command::SetMasterVolume {
                value,
                report: true,
                ..
            }) = midi_command(&MidiTarget::Master, cc, &state)
            else {
                panic!("expected master volume command");
            };
            assert!((value - expected).abs() < 0.01);
        }
        assert!(midi_command(&MidiTarget::Master, 128, &state).is_none());
    }

    #[test]
    fn relative_encoder_sends_direction_not_absolute_level() {
        let state = RackState::empty();
        let mut previous = None;
        for (cc, direction) in [(0, -1.0), (1, 1.0)] {
            let steps = relative_steps(MidiMode::Relative, cc, &mut previous);
            assert!(matches!(
                mapped_midi_command(&MidiTarget::Master, cc, &state, steps),
                Some(Command::SetMasterVolume { relative: true, value, .. }) if value == direction
            ));
        }
    }

    #[test]
    fn relative_position_knob_uses_deltas_and_never_jumps_to_the_first_position() {
        let mut previous = None;
        let mode = MidiMode::RelativeFromAbsolute;
        assert_eq!(relative_steps(mode, 109, &mut previous), None);
        assert_eq!(relative_steps(mode, 108, &mut previous), Some(-1.0));
        assert_eq!(relative_steps(mode, 108, &mut previous), None);
        assert_eq!(relative_steps(mode, 110, &mut previous), Some(2.0));
        previous = None;
        assert_eq!(relative_steps(mode, 1, &mut previous), None);
        assert_eq!(relative_steps(mode, 0, &mut previous), Some(-1.0));
    }

    #[test]
    fn maps_effect_by_symbol_and_skips_missing_targets() {
        let mut state = RackState::empty();
        let target = MidiTarget::Parameter {
            id: "delay".into(),
            symbol: "delay.mix".into(),
        };
        assert!(midi_command(&target, 127, &state).is_none());
        state.plugins.push(PluginState {
            id: "delay".into(),
            uri: "guitarix-internal:delay".into(),
            name: "Delay".into(),
            bypassed: false,
            fixed: false,
            parameters: vec![Parameter {
                index: 3,
                name: "Mix".into(),
                symbol: "delay.mix".into(),
                value: 0.0,
                default: 0.0,
                minimum: -10.0,
                maximum: 20.0,
                step: 0.1,
                hints: 0,
            }],
            values: Default::default(),
        });
        assert!(matches!(
            midi_command(&target, 127, &state),
            Some(Command::SetParameter {
                index: 3,
                value: 20.0,
                report: true,
                ..
            })
        ));
        state.plugins[0].parameters[0].hints = 1;
        assert!(matches!(
            midi_command(&target, 63, &state),
            Some(Command::SetParameter { value: -10.0, .. })
        ));
        let bypass = MidiTarget::Bypass { id: "delay".into() };
        assert!(matches!(
            midi_command(&bypass, 63, &state),
            Some(Command::SetBypass { bypassed: true, .. })
        ));
        assert!(matches!(
            midi_command(&bypass, 64, &state),
            Some(Command::SetBypass {
                bypassed: false,
                ..
            })
        ));
    }
}
