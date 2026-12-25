"""Build the desktop profile from the pinned package metadata before patching."""
from pathlib import Path
import tomllib

HOME = "https://github.com/Dima111212121/Resonara"


def apply(out: Path):
    package = tomllib.loads((out / "Cargo.toml").read_text(encoding="utf-8"))["package"]
    original = package["name"]
    display = original.capitalize()
    site = f"https://{original}.rocks/"
    repository = package["repository"].removeprefix("https://github.com/")
    # Preserve third-party copyright, license files, metadata and skin archive names.
    for path in [out / "build.rs", *(out / "src").rglob("*.rs"), *(out / "assets/i18n").glob("*.po")]:
        src = path.read_text(encoding="utf-8")
        text = (src.replace(f"rocks.{original}.{display}", "io.github.dima111212121.resonara")
                .replace(display, "Resonara")
                .replace(repository, "Dima111212121/Resonara")
                .replace(original + "::", "resonara_core::")
                .replace(site + "download/", HOME + "/releases"))
        for guide in ["getting-started/#make-a-spotify-app", "settings-and-files/#custom-themes",
                      "soloist/", "troubleshooting/#audio-key", "troubleshooting/#rate-limits"]:
            text = text.replace(site + guide, HOME + "#spotify")
        if path.name in ("ribbon_tests.rs", "wide_tests.rs"):
            text = text.replace('wmp.title, "Resonara ', f'wmp.title, "{display} ')
        if path.name == "paths.rs":
            text = text.replace(f'"me", "paolino", "{original}"', '"io", "Dima111212121", "resonara"').replace(original, "resonara")
        elif path.name in ("entrypoint.rs", "updates.rs", "single_instance.rs"):
            text = text.replace(f'"{original}"', '"resonara"').replace(original + "-data", "resonara-data")
        if path.name == "updates.rs":
            text = text.replace(f"curl -fsSL {site}install | sh", HOME + "/releases")
            text = text.replace("Self::Repository { .. } => Some(INSTALLER)", "Self::Repository { .. } => None")
            text = text.replace("command(), Some(INSTALLER)", "command(), None")
        if text != src:
            path.write_text(text, encoding="utf-8", newline="\n")
    (out / "src" / f"{original}.rs").rename(out / "src/resonara_main.rs")
