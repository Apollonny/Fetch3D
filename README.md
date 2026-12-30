# Fetch3D

Fetch3D is a local model hub client for fetching models from Sketchfab and CGTrader, processing downloaded assets, and converting them with OpenSceneGraph or Blender.

## Requirements

- Rust toolchain with the `x86_64-pc-windows-gnu` target for Windows builds
- OpenSceneGraph `osgconv` for model conversion
- Blender for `.blend` export

The application stores local paths and preferences in `fetch3d_config.json` in the project directory. Create that file on your machine and set `output_path`, `blender_path`, and `osgconv_path` to your local paths. The local config file is ignored by Git.

## Build

```powershell
cargo build --release
```

On Windows, the resource icon build uses `windres` when available on `PATH` and skips the icon when it is not.

## Website

The open-source website source is in [website/](website/README.md) and is deployed at [fetch3d.vercel.app](https://fetch3d.vercel.app).

