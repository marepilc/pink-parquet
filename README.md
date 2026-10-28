# Pink Parquet

**Pink Parquet** is a lightweight, high-performance viewer and explorer for Parquet, CSV/TSV and JSON files. It
provides a clean, modern interface for analyzing data using powerful SQL queries and seamless file management.

### Key Features

- **Blazing Fast**: Powered by [DuckDB](https://duckdb.org/). Parquet files are read on demand, so even large files open
  instantly; long queries can be stopped.
- **SQL Explorer**: Full DuckDB SQL for querying your data. Filter, aggregate, and join multiple files effortlessly, and
  query earlier results by their tab name.
- **Multi-File Sessions**: Open multiple files in tabs. Each file is automatically registered as a table in the SQL
  engine.
- **Smart Autocomplete**: SQL editor with context-aware completion for SQL keywords, table names, and column names.
- **In-Depth Metadata**: View detailed file statistics including row counts, schema details, compression types, and row
  group information.
- **Modern Desktop Experience**: Built with Tauri for a native feel, small footprint, and high performance on Windows
  , macOS, and Linux.
- **Drag & Drop**: Quickly open files by dropping them anywhere in the application.

### Tech Stack

- **Frontend**: [Svelte 5](https://svelte.dev/) for a reactive and
  beautiful UI.
- **Backend**: [Rust](https://www.rust-lang.org/) with [Tauri](https://tauri.app/) for secure and efficient desktop
  integration.
- **Data Engine**: [DuckDB](https://github.com/duckdb/duckdb), embedded, for reading files and running SQL.

### Screenshot

![Screenshot](img/app_screenshot.png)

## Installation

The easiest way to install **Pink Parquet** is to download the pre-built binaries for your operating system
from [www.pinkparquet.com](https://www.pinkparquet.com) or
the [Releases](https://github.com/marepilc/pink-parquet/releases) page.

### Windows

1. Download the `.msi` (or `-setup.exe`) installer — `x64` for most PCs, `arm64` for Windows on ARM.
2. Run the installer and follow the instructions.

### macOS

1. Download the `.dmg` file — `aarch64` for Apple Silicon (M1 and newer), `x64` for Intel Macs.
2. Open the `.dmg` file and drag **Pink Parquet** to your **Applications** folder.
3. The app is not notarized by Apple. If macOS says the app "is damaged" or "can't be opened", run:
   ```bash
   xattr -cr "/Applications/Pink Parquet.app"
   ```

### Linux

- **AppImage** (any distribution):
  ```bash
  chmod +x Pink.Parquet_*.AppImage
  ./Pink.Parquet_*.AppImage
  ```
- **Debian / Ubuntu**: `sudo apt install ./Pink.Parquet_*_amd64.deb`
- **Fedora / openSUSE**: `sudo dnf install ./Pink.Parquet-*.x86_64.rpm`

## Building from Source

### Prerequisites

- **Rust**: [Install via rustup](https://rustup.rs/)
- **Node.js**: [LTS version recommended](https://nodejs.org/)
- **Tauri Dependencies**: Follow the [Tauri setup guide](https://v2.tauri.app/start/prerequisites/) for
  your OS.

### Build Steps

1. Clone the repository:
   ```bash
   git clone https://github.com/marepilc/pink-parquet.git
   cd pink-parquet
   ```

2. Install dependencies:
   ```bash
   npm install
   ```

3. Run in development mode:
   ```bash
   npm run tauri dev
   ```

4. Build for production:
   ```bash
   npm run tauri build
   ```

### Releases

Release builds are produced by GitHub Actions (`.github/workflows/release.yml`). After bumping the version in
`package.json`, `src-tauri/tauri.conf.json` and `src-tauri/Cargo.toml`, push a matching tag:

```bash
git tag v2.1.3
git push origin v2.1.3
```

The workflow builds macOS (Apple Silicon + Intel), Windows (x64 + ARM64) and Linux (AppImage, deb, rpm) packages and
attaches them to a draft release, which can be reviewed and published on GitHub.

## Contributing

Contributions are what make the open-source community such an amazing place to learn, inspire, and create. Any
contributions you make are **greatly appreciated**.

1. Fork the Project
2. Create your Feature Branch (`git checkout -b feature/AmazingFeature`)
3. Commit your Changes (`git commit -m 'Add some AmazingFeature'`)
4. Push to the Branch (`git push origin feature/AmazingFeature`)
5. Open a Pull Request

## License

Distributed under the MIT License. See `LICENSE` for more information.

