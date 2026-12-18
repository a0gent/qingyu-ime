use std::io::{self, Write};
use std::time::Instant;

use qingyu_core::{AiConfig, ImeEngine, LlmClient};

use crate::llm_manager::{DeviceMode, ModelTier, SharedLlm};

/// Interactive console playground to test Full Pinyin fast-track, AI reranking,
/// ghost-text continuation, and compare Light (LFM2-350M) vs Smart (Qwen3-0.6B) models!
pub fn run_playground(engine: &mut ImeEngine, llm: SharedLlm) {
    println!("============================================================");
    println!("  轻语输入法 QingyuIME — 交互测试与双模型对比台");
    println!("============================================================");
    println!("输入全拼测试快慢双轨预测，支持以下命令：");
    println!("  /light   切换到轻量模型 (LFM2-350M Q4)");
    println!("  /smart   切换到主力模型 (Qwen3-0.6B Q4)");
    println!("  /off     关闭 AI (纯快轨 <2ms)");
    println!("  /vulkan  算力切到 Vulkan 显卡优先");
    println!("  /cpu     算力切到纯 CPU");
    println!("  /clear   清空上下文");
    println!("  /quit    退出");
    println!("------------------------------------------------------------");

    let stdin = io::stdin();
    let mut line = String::new();

    loop {
        print!("\n[上下文: {}]\n全拼> ", engine.context());
        let _ = io::stdout().flush();
        line.clear();
        if stdin.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let input = line.trim();
        if input.is_empty() {
            continue;
        }
        match input {
            "/quit" | "/exit" => break,
            "/clear" => {
                engine.clear_context();
                println!("已清空上下文。");
                continue;
            }
            "/light" => {
                llm.lock().unwrap().set_tier(ModelTier::Light);
                println!("已切换至：{}", ModelTier::Light.display_name());
                continue;
            }
            "/smart" => {
                llm.lock().unwrap().set_tier(ModelTier::Smart);
                println!("已切换至：{}", ModelTier::Smart.display_name());
                continue;
            }
            "/off" => {
                llm.lock().unwrap().set_tier(ModelTier::Off);
                println!("已切换至：{}", ModelTier::Off.display_name());
                continue;
            }
            "/vulkan" => {
                llm.lock().unwrap().set_device(DeviceMode::AutoVulkan);
                println!("算力已切换至：Vulkan (失败自动回退 CPU)");
                continue;
            }
            "/cpu" => {
                llm.lock().unwrap().set_device(DeviceMode::CpuOnly);
                println!("算力已切换至：纯 CPU");
                continue;
            }
            _ => {}
        }

        let t0 = Instant::now();
        let fast = engine.query_fast(input, 0, 5);
        let fast_us = t0.elapsed().as_micros();
        println!("切分: {}  [快轨耗时: {:.2} ms]", fast.preedit, fast_us as f64 / 1000.0);
        for (idx, c) in fast.candidates.iter().enumerate() {
            println!("  {}. {}", idx + 1, c.text);
        }

        let mut chosen = fast
            .candidates
            .first()
            .map(|c| c.text.clone())
            .unwrap_or_default();

        // Slow-track AI rerank & ghost continuation
        let (started, endpoint, tier_name) = {
            let mut g = llm.lock().unwrap();
            let ok = g.ensure_started();
            (ok, g.endpoint(), g.tier().display_name().to_string())
        };

        if started {
            let client = LlmClient::new(AiConfig {
                endpoint,
                ..Default::default()
            });
            let fast_texts: Vec<String> = fast.candidates.iter().map(|c| c.text.clone()).collect();
            if let Some(rr) = client.rerank_pinyin(engine.context(), &fast.syllables, &fast_texts) {
                println!(
                    "  ✦ [AI 重排 | {} | {} ms] -> {}",
                    tier_name, rr.latency_ms, rr.text
                );
                chosen = rr.text;
            }

            engine.commit(input, &chosen);

            if let Some(ghost) = client.predict_ghost(engine.context()) {
                println!(
                    "  ⇢ [Tab 灰字续写 | {} ms] {}{}",
                    ghost.latency_ms, chosen, ghost.text
                );
            }
        } else {
            engine.commit(input, &chosen);
        }
    }
}
