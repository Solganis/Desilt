# Assets

[desilt.ico](desilt.ico) contains the Desilt logo in eight sizes from 16 to 256 pixels. On Windows, [build.rs](../build.rs) embeds the icon in `desilt.exe`. The broom in the letter D has three tufts at sizes up to 24 pixels, four at 32 pixels and five at 48 pixels and above. A test in [icon.rs](../src/icon.rs) checks that each size matches the window icon.

`icons.ttf` holds eight icons cut out of Google's Material Symbols Outlined font, licensed under the Apache License 2.0, see `LICENSE-APACHE.txt`. It is not part of this project's own code. The icons are `search`, `settings`, `arrow_back`, `expand_more`, `warning`, `shield`, `check` and `info`, each under the code point it has in the full font.

The file was cut from the variable font `MaterialSymbolsOutlined[FILL,GRAD,opsz,wght].ttf` of the `google/material-design-icons` repository with fontTools. The font is first pinned to weight 400, no fill, grade 0 and the optical size of 20 points with `varLib.instancer`. Then `subset` keeps the glyphs by the code points the `.codepoints` file beside the font lists, and drops the layout tables, the hinting, the glyph names and the name records:

```
fonttools varLib.instancer MaterialSymbolsOutlined[FILL,GRAD,opsz,wght].ttf wght=400 FILL=0 GRAD=0 opsz=20 -o pinned.ttf
pyftsubset pinned.ttf --unicodes=U+EF7A,U+E8B8,U+E5C4,U+E5CF,U+F083,U+E9E0,U+E668,U+E88E --layout-features= --no-hinting --name-IDs= --drop-tables+=GSUB,GPOS,GDEF,STAT --recalc-bounds --output-file=icons.ttf
```

The font cut from had the SHA-256 `77ff1c20896afc6f1abf7d57fc408234dfd021ab050b63e0442e71d6c9f0d6b8`, and fontTools was 4.67.0. With `tune` (U+E429) in place of `settings` these commands give the earlier file again, the date in `head` aside. To add an icon, cut the file again with the longer list and add the code point to `theme::icon`.
