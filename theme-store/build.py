#!/usr/bin/env python3
"""Write the theme store's index.json from store.toml and themes/*.toml."""
import json
import pathlib
import sys
import tomllib

here = pathlib.Path(__file__).parent
themes = []
for theme_id, version in tomllib.loads((here / "store.toml").read_text()).items():
    source = (here / "themes" / f"{theme_id}.toml").read_text()
    tomllib.loads(source)
    themes.append({"id": theme_id, "version": version, "toml": source})
json.dump({"themes": themes}, sys.stdout, ensure_ascii=False, separators=(",", ":"))
