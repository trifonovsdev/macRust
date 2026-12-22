# The film

The film in the main README. It is drawn with the shell's own code: the menu
bar, menus, Dock, Mission Control, app switcher, Finder, search and Control
Center are the components from `crates/ui`. The wallpapers, windows and app
icons around them are made for the film (`src/paper.rs`).

```sh
film/render.sh film.mp4                          # the whole film, needs ffmpeg
cargo run --release -- still 5,13 out/%.png      # single frames, from film/
```

This crate is not part of the workspace, so building macRust does not touch it.

- Music: Frédéric Chopin, Prelude in A major, Op. 28 No. 7. Recording from
  [Musopen, The Complete Chopin Collection](https://archive.org/details/musopen-chopin),
  released under CC0 1.0.
- Type: Newsreader, SIL Open Font License ([fonts/OFL.txt](fonts/OFL.txt)).
