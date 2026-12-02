# Guitar Rack

Guitar Rack runs the Guitarix DSP engine as a supervised child process on PipeWire. The supervisor and Qt status interface stay available while the DSP process restarts after an audio-server or engine failure.

The master slider is shared across Electric, Acoustic, and Bass. Its level is saved separately from the presets. It uses the same cubic gain curve as PulseAudio and PipeWire-Pulse: 0% mutes, 50% is −18.1 dB, and 100% is unity gain. The slider extends to +4 dB for boost.

Electric, Acoustic, and Bass use Guitarix’s **Volume** effect for per-preset gain. It sits at the end of each mono chain, before stereo effects, and is saved with the preset independently of Master.

To add missing Volume effects to an existing bank, stop the engine and run `python3 presets/add-volume-effects.py "/path/to/my stuff.gx"`. The script backs up the bank and leaves existing enabled Volume effects unchanged.

The rack input has a **−65 dBFS RMS noise gate** with a 2 ms attack, 25 ms hold, and 150 ms release. It runs before the amp and effects so closing it doesn't cut off reverb already ringing. Set `GUITAR_RACK_INPUT_GATE=0` when launching the engine to bypass the gate for comparison.

## MIDI knobs and pedals

1. In your PipeWire/JACK patchbay, connect your MIDI controller’s output to `guitar-rack-dsp:midi_in_1`.
2. Right-click the master slider, an effect control, or an effect's ON/OFF button and select **MIDI Learn (Relative Knob)** for an endless encoder like Channel Mixer's piano knob, or **MIDI Learn (Absolute Knob or Pedal)** for an absolute control. Turn the knob or move the pedal within 15 seconds. Click the prompt to cancel.
3. To use a different knob, right-click the same control and choose **Replace MIDI Assignment** for the new knob's mode. The old assignment stays in place until the new one is learned. To clear it without replacing it, choose **Remove MIDI assignment**.

Relative Learn works with both `0`/`1` encoders and knobs that send positions. For position-based knobs it applies the change between readings, so the fader starts from its current setting rather than jumping. It does not reprogram the hardware: a knob that stops sending at 0 or 127 still has those limits. Absolute Learn maps the full 0–127 range directly; the master maps from mute to unity gain, and switches turn on at 64 or above. Assignments are saved across restarts and shared across presets wherever the mapped control is present. Reusing a MIDI channel/CC pair moves its assignment to the new control. Bank-select CCs (0 and 32) and channel-mode CCs (120–127) are reserved.

If MIDI Learn times out, check that the controller is linked to the rack's **MIDI** input. A manual PipeWire link may need to be recreated after the DSP or controller reconnects.

To reconnect automatically, start the engine with the controller's exact output port name from `pw-link -o`. For example:

```sh
GUITAR_RACK_MIDI_SOURCE='Midi-Bridge:SMK25V2: Bluetooth (capture)' \
  nix develop -c cargo run --bin guitar-rack-engine
```

## Development

```sh
nix develop
cargo run --bin guitar-rack-engine
cargo run --bin guitar-rack
```

If the default `my stuff/main` preset is missing, Guitar Rack starts with the Guitarix scratchpad. To start with another existing preset, set `GUITAR_RACK_BANK` and `GUITAR_RACK_PRESET` when launching the engine. Set `GUITAR_RACK_PRESET_DIR` if your Guitarix banks are stored elsewhere.
