"""Enable the native Guitarix Volume effect in existing instrument presets."""

import argparse
import json
import os
import shutil
import tempfile
from pathlib import Path


def add_volume_effects(bank):
    changed = []
    for i in range(2, len(bank) - 1, 2):
        name = bank[i]
        if name not in ("main", "Acoustic", "Rock Bass"):
            continue
        engine = bank[i + 1]["engine"]
        old_trim = engine.pop("amp.rack_preset_gain", None)
        if engine.get("ui.gain") and engine.get("gain.on_off"):
            if old_trim is not None:
                changed.append(name)
            continue
        engine.update({
            "gain.gain": engine.get("gain.gain", 0) if old_trim is None else old_trim,
            "gain.on_off": 1,
            "gain.position": 99,
            "gain.pp": "post",
            "ui.gain": 1,
        })
        changed.append(name)
    return changed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bank", type=Path)
    path = parser.parse_args().bank
    original = path.read_bytes()
    bank = json.loads(original)
    changed = add_volume_effects(bank)
    if not changed:
        print("Volume is already enabled in the instrument presets.")
        return
    with tempfile.NamedTemporaryFile(dir=path.parent, prefix=path.name + ".backup-",
                                     delete=False) as backup:
        backup.write(original)
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent,
                                     prefix="volume-effects-", delete=False) as temporary:
        json.dump(bank, temporary, indent=2, ensure_ascii=False)
        temporary.write("\n")
    try:
        if path.read_bytes() != original:
            raise SystemExit("Preset bank changed while preparing the update; retry with the engine stopped.")
        shutil.copymode(path, temporary.name)
        os.replace(temporary.name, path)
    finally:
        Path(temporary.name).unlink(missing_ok=True)
    print(f"Updated Volume settings in {', '.join(changed)}. Backup: {backup.name}")


if __name__ == "__main__":
    main()
