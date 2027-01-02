# Translations

Each `CODE.tsv` holds one language: the English text of the source, a tab and the translation. What
a file leaves out shows in English. `{names}` and dates like `%B %-d` stay as they are, in the order
the language needs.

To add a language, copy `es.tsv`, translate it, list it in `src/i18n.rs` and add a view in it to
`scripts/visual.json`. To report a mistake, [open an issue](https://github.com/chess10kp/runecord/issues).

A native speaker who has read a whole file adds a line to `reviewed.tsv`; until then the settings
say that nobody has.

`scripts/languages.py` checks the files and counts what they cover; `--missing CODE` lists what is
left and `--write` updates this table.

<!-- table -->
2985 strings:

| Language | Translated | Missing | Same as English | Covered | Read by a native speaker |
| --- | ---: | ---: | ---: | ---: | --- |
| de | 2909 | 0 | 76 | 100.0 % | not yet |
| es | 2960 | 0 | 25 | 100.0 % | not yet |
| fr | 2924 | 0 | 61 | 100.0 % | not yet |
| pt-BR | 2945 | 0 | 40 | 100.0 % | not yet |
<!-- /table -->
