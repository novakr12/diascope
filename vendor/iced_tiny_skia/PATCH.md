# Changes to `iced_tiny_skia`

A copy of [`iced_tiny_skia` 0.14.1](https://crates.io/crates/iced_tiny_skia), used through
`[patch.crates-io]` in the root `Cargo.toml`. Everything not listed here is unchanged.

| File | Change | Why |
| --- | --- | --- |
| `src/raster.rs` | `Pipeline::copy` writes opaque pictures that already have the size on screen straight into the window | A full window of photos takes 4 ms instead of 22 ms at 2560×1440, and no second copy of each photo is kept in memory |
| `src/raster.rs` | `Pipeline::draw` starts scaled pictures at their exact position | They were drawn up to one source pixel too far up and left, over whatever is there |
| `src/engine.rs` | `draw_image` tries `Pipeline::copy` first | |
| `src/engine.rs` | `draw_quad` writes opaque rectangles without rounded corners straight into the window | Plain backgrounds took 16 ms of every frame at 2560×1440 while a photo was dragged |
| `src/engine.rs`, `src/lib.rs` | `ClipMask` builds the clip mask only when something crosses the edge of its layer, and remembers what it covers | The mask is as large as the window and was rebuilt for every layer |
| `src/layer.rs` | `damage` limits moved pictures to their layer, as it does for quads | Photos that stick out above the visible part of the grid had the bar above it repainted with every scroll step |
| `src/layer.rs` | `visible_bounds` repaints the whole clip area of centered and right-aligned text | Its position is the middle or the end of the line, so changed text was repainted next to the text |
| `src/engine.rs`, `src/text.rs` | Text from `fill_text` is clipped when the text itself crosses the edge | The clip area was compared with itself, so headings of the grid were painted over the bar above it |
| `src/engine.rs` | `fill_plain` does the same for see-through rectangles | The library darkens behind a photo while it opens, over the whole window in every frame |
| `src/window/compositor.rs` | `wait_for_screen` waits for the next screen refresh on Windows | Nothing else paces frames there: they came as fast as they could be drawn, at uneven moments |
| `src/window/compositor.rs` | `merge_large` turns many large repaints into one | Overlapping areas were painted several times |

The tests are at the end of `engine.rs`, `layer.rs`, `raster.rs` and `compositor.rs`. One of
them changes random scenes and compares the partial repaint with a full one:

```bash
cargo test -p iced_tiny_skia
```

## Moving to a new `iced` version

1. Replace everything except this file with the contents of the matching
   `iced_tiny_skia-<version>.crate`.
2. Apply the changes above again. `diff -r` against the published 0.14.1 shows them.
3. Format with `rustfmt --edition 2024 --config max_width=80`, as upstream does.
4. Run the tests above and `cargo tree -i iced_tiny_skia --depth 0`, which must name `vendor/`.
