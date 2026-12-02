# Guitar Rack

Guitar Rack runs the Guitarix DSP engine as a supervised child process on PipeWire. The supervisor and Qt status interface stay available while the DSP process restarts after an audio-server or engine failure.

The master slider is shared across Electric, Acoustic, and Bass. Its level is saved separately from the presets. It uses the same cubic gain curve as PulseAudio and PipeWire-Pulse: 0% mutes, 50% is −18.1 dB, and 100% is unity gain. The slider extends to +4 dB for boost.

Electric, Acoustic, and Bass use Guitarix’s **Volume** effect for per-preset gain. It sits at the end of each mono chain, before stereo effects, and is saved with the preset independently of Master.

To add missing Volume effects to an existing bank, stop the engine and run `python3 presets/add-volume-effects.py "/path/to/my stuff.gx"`. The script backs up the bank and leaves existing enabled Volume effects unchanged.

The rack input has a **−65 dBFS RMS noise gate** with a 2 ms attack, 25 ms hold, and 150 ms release. It runs before the amp and effects so closing it doesn't cut off reverb already ringing. Set `GUITAR_RACK_INPUT_GATE=0` when launching the engine to bypass the gate for comparison.

## Development

```sh
nix develop
cargo run --bin guitar-rack-engine
cargo run --bin guitar-rack
```

If the default `my stuff/main` preset is missing, Guitar Rack starts with the Guitarix scratchpad. To start with another existing preset, set `GUITAR_RACK_BANK` and `GUITAR_RACK_PRESET` when launching the engine. Set `GUITAR_RACK_PRESET_DIR` if your Guitarix banks are stored elsewhere.
