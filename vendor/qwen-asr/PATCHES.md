# Changes from upstream

This is [qwen-asr](https://github.com/huanglizhuo/QwenASR) 0.11.5 from crates.io
(MIT, see `LICENSE`). Upstream builds only on Unix; Rambler also needs Windows.
[Upstream issue 28](https://github.com/huanglizhuo/QwenASR/issues/28) asks for
the same. Return to the crates.io release once it supports Windows.

- `src/safetensors.rs`, `src/int8_sidecar.rs`: files are mapped with `memmap2`,
  and read and written through `std` instead of `libc`.
- `src/kernels/mod.rs`: `superpage_vec` aligns to superpages only on Unix.
- `src/kernels/pool.rs`: `std::thread::yield_now` replaces `libc::sched_yield`.
- `src/kernels/portable_blas.rs` (new): `cblas_sgemm` on the pure-Rust `gemm`
  crate. Without it, builds with no system BLAS fall back to scalar loops.
- `Cargo.toml`, `build.rs`: the `blas` feature works on every platform. System
  OpenBLAS on Linux moved to the new `openblas` feature. Only an `rlib` is built.
- Left out: `README.md`, `CHANGELOG.md`, and the tests that need model files.
