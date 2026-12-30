# voxbench

跨平台语音识别（ASR）评测工作台。voxbench 用进程隔离的适配器来跑语音
识别引擎，提供透明的文本归一化、词级对齐 diff，以及 WER 看不到的
流式质量指标。

## 为什么做这个工具

**流式识别的句子接缝处会丢词。** 实测中发现：TinyASR 的流式会话偶尔
会在句子的边界丢掉一个很短的小词——例如英文一个 0.04 秒的 "It" 正好
落在 commit1 以 `...megabytes.` 结束、commit2 以 `Runs...` 开始之间，
finish 时的段落重建（replace）也没有把它找回来；而同一引擎的离线整
文件识别结果是完整干净的。只看相对标准答案的 WER 无法定位这类丢失，
voxbench 的**「流式 vs 文件离线偏差」**指标把流式输出与*同一引擎*的
离线全上下文输出直接对比，丢失的 `It` 会立刻现形，并且在 HTML 报告
的每条样本 diff 里可以直接查看。

**算法延迟不等于机器速度。** commit lag（提交延迟）和 partial
flicker（中间结果抖动）都基于 `t_audio`（事件发生时已推送的音频秒数）
计算，与 CPU 速度无关，手机上和工作站上可以互相比较；解码 RTF 和
倍速（x-realtime）则单独作为机器相关的性能指标报告。

**归一化是评分的一部分。** TinyASR 会把「twenty twenty six」识别成
`2026`。voxbench 对标准答案和识别结果做对称、确定、文档化的归一化
（含年份式数字短语），避免这类差异被误算成 WER 错误；报告中会注明
每个数字使用的归一化配置。

**引擎是常驻子进程，不是库调用。** 每个真实引擎都在独立的子进程里
运行，通过极简的行协议通信。引擎崩溃不会拖垮评测框架；任何语言的
引擎都可以接入；GPL-3.0 的 TinyASR 桥接进程与 Apache-2.0 的核心在
链接层面完全隔离。

## 快速上手

```sh
# 1. 内置 mock 基准：无需任何模型即可运行
cargo run --release -- run --config configs/ci-mock.toml
# 打开 runs/ci-mock/report.html

# 2. 运行测试
cargo test

# 3. 真实引擎（TinyASR）冒烟测试
export TINYASR_MODEL_DIR=/path/to/tinyasr/models   # 解压后的 .tzf + silero_vad.onnx + tinypar.tpar
make -C adapters/tinyasr-c TINYASR_DIR=/path/to/tinyasr
./scripts/gen-smoke-data.sh                        # macOS：say + afconvert 生成测试音频
cargo run --release -- run --config configs/smoke-tinyasr.toml
```

## CI 回归门禁

```sh
voxbench compare baseline.json candidate.json --max-wer-delta 0.5
```

按（引擎 × 数据集）对比离线 micro 错误率（百分点）。任一组合超过阈值
或在候选结果中缺失时，以退出码 1 打印对比表；全部通过则打印 OK 并以
0 退出。

## 引擎 × 数据集选择与错误诚实性

引擎可以声明 `datasets = ["smoke-zh"]` 和/或 `langs = ["zh", "en"]` 白
名单；被排除的组合不会被调度（不出现在汇总表、图表或逐条错误列表
中，仅在脚注中注明）。被调度的组合若全部样本出错，`voxbench run` 会
打印醒目的错误横幅并以非零码退出，部分错误会计入汇总表的 `Err` 列——
配置错误的引擎无法再伪装成「全绿」的运行。

CER 使用中英混合分词：每个汉字是一个单位，每个连续的 `[a-z0-9]+`
拉丁/数字串是一个单位，因此中文文本里的 `Telegram` → `Philigram` 只
算一次替换，而不是八个字母错误。

## 接入自己的引擎

用任何语言实现 `jsonl` 协议（一次 init 握手 + 每条样本一行 JSON）即
可。30 行示例见 [`adapters/python/README.md`](adapters/python/README.md)，
仓库自带 `faster_whisper` 与 OpenAI 兼容 API 适配器。协议规范见
[`docs/PROTOCOL.md`](docs/PROTOCOL.md)。

## 许可证

- **Rust 核心**（`adapters/tinyasr-c/` 之外的全部内容）：Apache-2.0。
- **`adapters/tinyasr-c/`**（TinyASR 桥接）：GPL-3.0，作为独立子进程
  保持与 Apache-2.0 核心的隔离。详见
  [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md)。
- 接入的引擎/模型保留各自许可证；voxbench 不捆绑任何模型权重。
