#!/usr/bin/env python3
"""Write data/dialects/makecode-fields.json, which the project reader needs.

A saved MakeCode project names its blocks, fields and menu entries by their ids.
The running editors know what those stand for; `sources/live/crawl-fields.js`
reads it out of them. This script joins the four answers (micro:bit and
Calliope mini, German and English) into one table:

  blocks    type -> names of its fields and inputs, in reading order
  calliope  the same, where the Calliope mini editor differs
  words     type -> [German, English, category], for blocks the locales leave
            out because another block has the same words, and for older ones
  menus     type.field -> stored value -> [German label, English label]
"""
import json, pathlib, re

HERE = pathlib.Path(__file__).resolve().parent
OUT = HERE.parent / "scratchblocks-wasm/data/dialects/makecode-fields.json"
live = {(t, l): json.loads((HERE / f"sources/live/fields-{t}-{l}.json").read_text())
        for t in ("microbit", "calliope") for l in ("de", "en")}

# Direction marks around "<" and a unit's icon are for the screen only.
clean = lambda s: re.sub("[\u200e\u200f\ue000-\uf8ff]", "", s).replace("\n", "\\n").strip()

blocks = dict(live["microbit", "de"]["blocks"])
calliope = {}
for t, names in live["calliope", "de"]["blocks"].items():
    if t not in blocks:
        blocks[t] = names
    elif blocks[t] != names:
        calliope[t] = names
# In the toolbox only once a variable or a function exists.
blocks.setdefault("variables_change", ["v:VAR", "i:VALUE"])
blocks.setdefault("function_return", ["i:RETURN_VALUE"])
blocks.setdefault("device_play_note", ["i:note", "i:duration"])

# Older blocks that the toolbox no longer offers; the wording is the editors' own.
words = {
    "device_play_note": ["spiele Note %1 für %2", "play tone %1 for %2", "music"],
    "music_tone_playable": ["Ton %1 für %2", "tone %1 for %2", "music"],
    "device_start_melody": ["Beginne Melodie %1 Wiederhole %2", "start melody %1 repeating %2", "music"],
    "playMelody": ["spiele Melodie %1 im Tempo %2 (bpm)", "play melody %1 at tempo %2 (bpm)", "music"],
    "soundExpression_playSoundEffect": ["spiele Ton %1 %2", "play sound %1 %2", "music"],
}
blocks.setdefault("device_start_melody", ["i:melody", "d:options"])
blocks.setdefault("playMelody", ["i:melody", "i:tempo"])
blocks.setdefault("soundExpression_playSoundEffect", ["i:sound", "d:mode"])
locales = "".join((HERE.parent / f"scratchblocks-wasm/data/dialects/locales/makecode{c}-de.toml").read_text() for c in ("", "-calliope"))
for t in ("calliope", "microbit"):
    lines = {l: {r["t"]: r for r in map(json.loads, (HERE / f"sources/live/{t}-{l}.jsonl").read_text().splitlines())} for l in ("de", "en")}
    for name, r in lines["de"].items():
        one_field = r["spec"] == "%1"
        operator = name in ("logic_compare", "logic_operation", "math_arithmetic", "logic_boolean", "math_js_op", "math_js_round", "lists_create_with")
        if not (one_field or operator or re.search(rf'^"?{re.escape(name)}"? = ', locales, re.M)):
            category = clean(r["cat"]).lower()
            words[name] = [r["spec"], lines["en"].get(name, r)["spec"], {"array": "arrays", "images": "images"}.get(category, category)]

menus = {}
for t in ("microbit", "calliope"):
    en = live[t, "en"]["menus"]
    for key, options in live[t, "de"]["menus"].items():
        english = {str(v): clean(l) for l, v in en.get(key, [])}
        for label, value in options:
            menus.setdefault(key, {}).setdefault(str(value), [clean(label), english.get(str(value), clean(label))])

OUT.write_text(json.dumps({"blocks": blocks, "calliope": calliope, "words": words, "menus": menus},
                          ensure_ascii=False, separators=(",", ":"), sort_keys=True).replace('},"', '},\n"').replace('],"', '],\n"') + "\n")
print(len(blocks), "blocks,", len(calliope), "differ on the Calliope mini,", len(menus), "menus,", OUT.stat().st_size, "bytes")
