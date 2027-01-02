# Translations

Each `CODE.tsv` holds one language: the English text of the source, a tab and the translation. What
a file leaves out shows in English. `{names}` and dates like `%B %-d` stay as they are, in the order
the language needs.

To add a language, copy `es.tsv`, translate it, list it in `src/i18n.rs` and add a view in it to
`scripts/visual.json`. To report a mistake, [open an issue](https://github.com/chess10kp/runecord/issues).

A native speaker who has read a whole file adds a line to `reviewed.tsv`; until then the settings
say that nobody has.

`scripts/languages.py` checks the files and counts what they have; `--missing CODE` lists what is
left and `--write` updates this table.

The table only knows the strings the source gives to `tr`, `tf!`, `fill` or `date`, and those with a
row in some file. Text that goes past these shows in English and isn't counted, so 100 % doesn't mean
that nothing is in English: technical details of voice, screen sharing and the connection, in
parentheses or after a colon, and what Discord itself answers stay as they are.

<!-- table -->
3004 strings:

| Language | Translated | Missing | Same as English | Of the known strings | Read by a native speaker |
| --- | ---: | ---: | ---: | ---: | --- |
| de | 2927 | 0 | 77 | 100.0 % | not yet |
| es | 2979 | 0 | 25 | 100.0 % | not yet |
| fr | 2943 | 0 | 61 | 100.0 % | not yet |
| pt-BR | 2964 | 0 | 40 | 100.0 % | not yet |
<!-- /table -->
