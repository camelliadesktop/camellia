# cosmic_open_dialog — libcosmic's open-dialog example, unmodified

The system file chooser's acceptance app (S3.5,
`documentation/s3_file_chooser.md` §4.13). The example's source is
`//third_party/rust_crates/forks/libcosmic/examples/open-dialog/src/main.rs`,
compiled as it is upstream, as a module of `src/main.rs` (`#[path]`), whose
only job is what the example's own `main` cannot know to do: start
Camellia's runtime, then run the example's `App` with the example's
settings.

- Built with the example's default feature, `xdg-portal`, so it builds its
  filter with `FileFilter::glob`, which the Fuchsia back end also has.
- Edition 2024, not the example's 2021: outside `//third_party` the tree
  allows no older edition.
- It reads the picked file with `tokio::fs`, which is why the tree's tokio
  has `fs` on Fuchsia (`third_party_patches/README.md`).
- An ordinary element (`user_files.shard.cml`): its dialog shows its own
  `/documents` and the media folders. Launched by URL, not in the app
  library (`base_packages.gni`).

```
ffx session add fuchsia-pkg://camelliadesktop.org/cosmic_open_dialog#meta/cosmic_open_dialog.cm --name org.cosmic.OpenDialogDemo
```

Tests: T3 `open_dialog_example`, `open_dialog_example_read`.
