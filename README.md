# manifest + Manifest OS

> *Declare it. Share it. Deploy it.*

Two projects, kept in one workspace for now:

- **[`manifest/`](manifest/README.md)** — the engine and the `manifest` CLI.
  Declare a whole system in one `manifest.json` and apply it to the machine
  you're on. It knows nothing about installers or disks.
- **[`manifest-os/`](manifest-os/README.md)** — the metadistribution built on
  it: a live ISO and installer (GTK, text, or headless) that builds a whole
  system from a manifest, the System Snapshots app, the signed package repo,
  and the marketplace for shared manifests.

Dependencies go one way only: `manifest-os` uses `manifest` as a library and
runs the `manifest` binary inside the system it installs. Each folder is laid
out to become its own repository.

## Building

```bash
cargo build --release --workspace                          # manifest + manifest-os CLIs
cargo build --release --workspace --features manifest-os/gui   # + the GTK installer and System Snapshots
cargo test --workspace
```

Both build into the shared `target/` here.

## License

MIT
