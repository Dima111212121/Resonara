"""Brand display strings, translation keys and isolated desktop IDs after patching."""
from pathlib import Path


def apply(out: Path):
    for path in [out / "build.rs", *(out / "src").rglob("*.rs"), *(out / "assets/i18n").glob("*.po")]:
        src = path.read_text(encoding="utf-8")
        text = (src.replace("rocks.spotifast.Spotifast", "io.github.dima111212121.resonara")
                .replace("Spotifast", "Resonara")
                .replace("crmne/spotifast", "Dima111212121/Resonara")
                .replace("https://spotifast.rocks/getting-started/#make-a-spotify-app",
                         "https://github.com/Dima111212121/Resonara#spotify"))
        # The bundled WMZ files retain their original metadata. The visible
        # selection labels (SHIPPED) belong to the app, the archive titles do not.
        if path.name in ("ribbon_tests.rs", "wide_tests.rs"):
            text = text.replace('wmp.title, "Resonara ', 'wmp.title, "Spotifast ')
        if path.name == "paths.rs":
            text = text.replace('"me", "paolino", "spotifast"', '"io", "Dima111212121", "resonara"').replace("spotifast", "resonara")
        elif path.name in ("entrypoint.rs", "updates.rs", "single_instance.rs"):
            text = text.replace('"spotifast"', '"resonara"').replace("spotifast-data", "resonara-data")
        if text != src:
            path.write_text(text, encoding="utf-8", newline="\n")
