# Guitar Rack

Guitar Rack runs the Guitarix DSP engine as a supervised child process on PipeWire. The supervisor and Qt status interface stay available while the DSP process restarts after an audio-server or engine failure.

## Development

```sh
nix develop
cargo run --bin guitar-rack-engine
cargo run --bin guitar-rack
```

If the default `my stuff/main` preset is missing, Guitar Rack starts with the Guitarix scratchpad. To start with another existing preset, set `GUITAR_RACK_BANK` and `GUITAR_RACK_PRESET` when launching the engine. Set `GUITAR_RACK_PRESET_DIR` if your Guitarix banks are stored elsewhere.
