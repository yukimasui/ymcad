//! GPU に置いて描いた絵と、今までの描き方の絵を、画素で比べる。
//!
//! 絵にするには wgpu のアダプタ（lavapipe でよい）が要るので、`#[ignore]`。
//!
//! ```sh
//! cargo test -p cad-app -- --ignored --nocapture on_the_gpu --test-threads=1
//! ```
//!
//! 絵は `target/gpu-compare/` に、今までの絵・GPU の絵・差（見やすく強めてある）を横に並べて残す。

mod changes;
mod compare;
