# 参与开发

```bash
cargo test
cargo clippy --all-targets
cargo fmt --check
```

`tests/cli.rs` 用本机的模拟豆瓣运行真正的程序，不访问外网。术语见 [GLOSSARY.md](GLOSSARY.md)，设计见 [docs/superpowers/specs](docs/superpowers/specs)。写入参数以豆瓣移动网页的标记脚本 `talion/js/card/interest.js` 为准，接口出问题时先对照它。

发布新版本时，修改 `Cargo.toml` 里的 `version`，运行一次 `cargo build` 更新 `Cargo.lock`，然后推送到 `main`。三个系统的测试都通过后，GitHub Actions 会编译并发布，使用者随后自动收到更新。没有改版本号的推送不会发布。

README 里的图片由 `docs/assets/source/` 里的网页生成，改动后运行其中的 `render.sh`。图里的书目和记录都是演示数据。
