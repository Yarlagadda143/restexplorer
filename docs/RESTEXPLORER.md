# RestExplorer

Custom development branch of RustyFiles v1.1.5.

## Upstream

https://github.com/gelenmedya/rustyfiles

Original license and copyright notices preserved.

## Completed work

- Native Windows x64 release build
- Updated serde_json to 1.0.157
- Updated url to 2.5.9
- Updated Velopack ZIP dependency to 9.3
- Fixed Velopack ZIP API compatibility
- Resolved 17 dependency advisory matches
- Verified default file manager integration
- Verified Win+E interception
- Preserved Windows Explorer
- Preserved Windows security protections
- Collected native performance baseline

## Performance baseline

- Startup: 4.58x faster than Explorer
- 100,000-file folder: 4.30x faster
- Small file copying: 17.97x faster
- ZIP extraction: 10.85x faster
- Approximately 45 percent lower working-set RAM
- Search: 123,144 entries in 232 ms
- Large-file copying: optimization candidate

See benchmarks/baseline-v1.1.5.json.

## Build prerequisites

- Git
- Rust stable x86_64-pc-windows-msvc
- Visual Studio 2022 C++ Build Tools
- Windows SDK

## Build commands

cargo fetch --locked
cargo build --release --locked -p rf-app --bin rustyfiles

Output:
target/release/rustyfiles.exe

## Development roadmap

1. Large-file copy engine profiling
2. Startup latency improvements
3. Directory loading consistency
4. GPU and thumbnail profiling
5. Intelligent directory caching
6. File search optimization
7. RestExplorer branding

Performance improvements are not yet implemented.
Full functional regression and security audits remain pending.
