//! GÉNÉRÉ par scripts/model-table/gen_efforts.py (2026-12-24) : ne pas modifier à la main.
//! Niveaux d'effort des modèles, d'après models.dev (licence MIT, https://models.dev) : `(niveaux, modèles)`,
//! chacun séparé par des espaces.

/// Les niveaux d'un modèle, par identifiant sans organisation.
#[rustfmt::skip]
pub(crate) const EFFORTS: &[(&str, &str)] = &[
    ("high", "aion-2.0 aion-3.0 aion-3.0-mini deepseek-r1-0528 deepseek-r1t2-chimera ergo-1.0:tee exo-free flint-v1.1:free gemini-3-pro-image-preview gpt-5-pro lfm-2.5-24b-a2b lfm-3-1.7b lfm-3-1.7b:free reka-flash-3 sonar-pro-search"),
    ("high max", "coding-glm-5.2-free deepseek-v4-flash-latest deepseek-v4-pro-0423 glm-5-2 glm-5.2 glm-5.2-fast-preview glm-5.2-fp8 glm-5.2:thinking glm-5.3:thinking glm-5.4:thinking glm5.2"),
    ("high xhigh", "fugu fugu-max-v2.0 fugu-ultra-20260615 ring-2.6-1t-free"),
    ("high xhigh max", "fugu-max fugu-max-v2-0 fugu-ultra fugu-ultra-v1-0 fugu-ultra-v1-1 fugu-ultra-v2 fugu-ultra-v2-0 fugu-ultra-v2.0"),
    ("low high", "auto gemini-3-pro gemini-3-pro-image gemini-3-pro-preview gemini-omni-1.1-flash gemini-omni-1.2-flash glm-5.3-cyber-abliterated hy3-paid step-3-5-flash-2603 step-3.5-flash step-3.5-flash-2603"),
    ("low high max", "abliterated-model-large-v2 aion-3.5 aion-3.5-mini claw-high claw-low claw-medium coding-glm-5.3-flash-free coding-glm-5.3-free databricks-glm-5-3 databricks-glm-5-3-flash databricks-glm-5-4 databricks-kimi-k3 deepseek-flash deepseek-flash-1017 deepseek-flash-latest deepseek-v4-1-flash deepseek-v4-1-flash-260910 deepseek-v4-1-flash-261017 deepseek-v4-1-flash-economy-261017 deepseek-v4-flash deepseek-v4-flash-0731 deepseek-v4-flash-260425 deepseek-v4-flash-fast deepseek-v4-flash-free deepseek-v4-flash-vision-exp deepseek-v4-flash:free deepseek-v4-flash:web deepseek-v4-pro deepseek-v4-pro-0813 deepseek-v4-pro-260425 deepseek-v4-pro:0813 deepseek-v4.1-flash-1017 deepseek-v4.1-flash-1017-abliterated deepseek-v4.1-flash-1017-economy deepseek-v4.1-flash-1017-maas deepseek-v4.1-flash-1017-ultrafast deepseek-v4.1-flash-1017:peft:262144 deepseek-v4.1-flash-1017:peft:262144:serving deepseek-v4.1-flash-1214 deepseek-v4.1-flash-1214-economy deepseek-v4.1-flash-1214-free deepseek-v4.1-flash-1214-tee deepseek-v4.1-flash-1214-uncensored-tee deepseek-v4.1-flash-1214:peft:262144 deepseek-v4.1-flash-1214:peft:262144:serving deepseek-v4.1-flash-economy deepseek-v4.1-flash-free deepseek-v4.1-flash-maas deepseek-v4.1-flash-marathon deepseek-v4.1-flash-original deepseek-v4.1-flash-ultra-fast deepseek-v4.1-flash:1017 deepseek-v4.1-flash:1214 deepseek-v4.1-flash:free deepseek-v4p1-flash deepseek-v4p1-flash-1017 deepseek-v4p1-flash-1017-flex deepseek-v4p1-flash-1017-flex-spot deepseek-v4p1-flash-1017-spot deepseek-v4p1-flash-1017-ultrafast deepseek-v4p1-flash-1017-us deepseek-v4p1-flash-1017-us-spot deepseek-v4p1-flash-1214 deepseek-v4p1-flash-1214-flex deepseek-v4p1-flash-1214-flex-spot deepseek-v4p1-flash-1214-spot deepseek-v4p1-flash-1214-ultrafast deepseek-v4p1-flash-1214-us deepseek-v4p1-flash-1214-us-spot deepseek-v4p1-flash-spot deepseek-v4p1-flash-us deepseek-v4p1-flash-us-spot dolly1-security dolly2-security ernie-light-dt-1-0 fledge-alpha-free fw-deepseek-v4.1-flash fw-glm-5.3 fw-glm-5.3-flash glm-5-3 glm-5-3-flash glm-5-3-flash-260828 glm-5-3-flash-uncensored glm-5-4 glm-5-4-261123 glm-5.3 glm-5.3-abliterated glm-5.3-fast glm-5.3-flash glm-5.3-flash-abliterated glm-5.3-flash-apex glm-5.3-flash-apex-abliterated glm-5.3-flash-cybersecurity glm-5.3-flash-economy glm-5.3-flash-flex glm-5.3-flash-free glm-5.3-flash-nvfp4 glm-5.3-flash-tee glm-5.3-flash-ultra glm-5.3-flash-uncensored glm-5.3-flash-uncensored-roleplay glm-5.3-flash-uncensored-tee glm-5.3-flash:peft:262144 glm-5.3-flash:peft:262144:serving glm-5.3-flash:tee glm-5.3-flashx glm-5.3-flashx-legal glm-5.3-flex glm-5.3-free glm-5.3-marathon glm-5.3-prime glm-5.3-uncensored glm-5.3:peft:262144 glm-5.3:peft:262144:serving glm-5.3:tee glm-5.4 glm-5.4-economy glm-5p3 glm-5p3-fast glm-5p3-flash glm-5p3-flash-flex glm-5p3-flash-flex-spot glm-5p3-flash-spot glm-5p3-flash-ultrafast glm-5p3-flash-us glm-5p3-flash-us-spot glm-5p3-flex glm-5p3-flex-spot glm-5p3-spot glm-5p3-us glm-5p3-us-spot glm-fast-latest glm-flash-latest glm-latest glm5.3 glm5.3-754b glm5.3-flash global.zai.glm-5.4 hermes-high hermes-low hermes-medium hydra-1-flash intellect-4 intellect-4:free k3.1-pro k3.1-pro-highspeed k3.2-flash kimi-k3 kimi-k3-1-pro kimi-k3-1-pro-261024 kimi-k3-1-pro-abliterated kimi-k3-1-pro-highspeed kimi-k3.1-pro-abliterated kimi-k3.1-pro-economy kimi-k3.1-pro-fast kimi-k3.1-pro-highspeed kimi-k3.1-pro-uncensored kimi-k3.2-flash kimi-latest large mistral-5-flash mistral-5-nano morph-kimik31 nemochonk-flash-422b-a24b-preview nemochonk-nano-95b-a7b-preview nodecode-cyber-v1 oathbreaker-deepseek-v4.1-flash oathbreaker-deepseek-v4.1-flash-1214 oathbreaker-deepseek-v4.1-flash-fast oathbreaker-glm-5.3 oathbreaker-glm-5.3-flash oathbreaker-kimi-k3.1-pro oathbreaker-qwen4-35b-a3b openpangu-2.0-flash openpangu-2.0-pro orcacyber-glm-5.3 orcacyber-glm-5.4 orcacyber-step-5-preview orcacyber-ultra-1.0 orcacyber-zero-1.0 pulse-alpha-free sensenova-6.9-flash subq-savant-1.4 subq-savant-1.4-free subq-savant-1.5 ultramarine-1-flash ultramarine-1-flash-us umans-coder umans-deepseek-v4-flash-0731 umans-deepseek-v4.1-flash umans-deepseek-v4.1-flash-1017 umans-flash umans-glm-5.3 umans-glm-5.3-flash umans-kimi-k3 umans-kimi-k3.1-pro us.zai.glm-5.4 viv-fast x-preview-f-free z-ai-glm-5-3-flash z-ai-glm-5-4 zai-glm-5-3 zai-glm-5-3-flash zai-glm-5-4 zdev"),
    ("low high xhigh", "qwen4-35b-a3b-fast qwen4-35b-a3b-tee qwen4-35b-a3b:peft:262144 qwen4-35b-a3b:peft:262144:serving qwen4-max-free qwen4-max:thinking"),
    ("low high xhigh max", "deepseek-v4.1-flash-uncensored"),
    ("low medium", "nova-2-lite qwen38-flash-next-nvfp4"),
    ("low medium high", "agent-prime agent-standard amazon--nova-lite amazon.nova-2-lite-v1:0 anthropic--claude-4.5-opus anthropic-claude-4.5-sonnet anthropic-claude-haiku-4.5 anthropic.claude-opus-4-5-20251101-v1:0 arcee-trinity-large-thinking bytedance-pro-latest chat-latest claude-4-5-sonnet claude-4-6-sonnet claude-haiku-4.5 claude-opus-4-5 claude-opus-4-5-20251101 claude-opus-4-5-think claude-opus-4-5@20251101 claude-opus-4.5 claude-opus4-5 claude-opus4-6 claude-opus4-7 claude-opus4-8 claude-sonnet-4.5 code-prime code-standard databricks-claude-haiku-5-5 databricks-gemini-3-7-flash databricks-gemini-3-8-flash databricks-gemini-4-argon databricks-gpt-5-4 databricks-gpt-5-4-mini databricks-gpt-5-4-nano databricks-gpt-5-5 databricks-gpt-5-6-luna databricks-gpt-5-6-terra databricks-gpt-oss-120b databricks-gpt-oss-20b deepseek-pro-latest doubao-seed-1.8 doubao-seed-2.0-lite doubao-seed-2.0-mini doubao-seed-2.0-pro doubao-seed-code duo-chat-opus-4-5 ernie-5-5-flash-preview eu.amazon.nova-2-lite-v1:0 eu.anthropic.claude-opus-4-5-20251101-v1:0 flint-v1.1 fusion fusion-flash fusion-mini gemini-2.5-flash gemini-2.5-flash-lite gemini-2.5-pro gemini-3-1-flash-lite gemini-3-1-pro gemini-3-1-pro-preview gemini-3-5-flash gemini-3-7-flash gemini-3-8-flash gemini-3.1-pro gemini-3.1-pro-preview gemini-3.1-pro-preview-customtools gemini-3.1-pro-preview:official gemini-3.7-flash gemini-3.8-flash gemini-3.8-flash:low-cost gemini-3.8-live gemini-3.8-live-extended-thinking gemini-4-argon gemini-4-argon-contributor gemini-4-carbon gemini-4-carbon:low-cost gemini-flash-latest gemini-pro-latest global.amazon.nova-2-lite-v1:0 global.anthropic.claude-opus-4-5-20251101-v1:0 gpt-5-3-codex gpt-5-4-nano gpt-5-codex gpt-5.1-codex gpt-5.1-codex-mini gpt-5.4-image-2 gpt-oss-120b gpt-oss-120b-cs gpt-oss-120b-maas gpt-oss-120b-ultra gpt-oss-20b gpt-oss-safeguard-120b gpt-oss-safeguard-20b gpt-oss:120b gpt-oss:20b gpt-sol-latest green-r green-r-raw grok-3-mini grok-4-1-fast-reasoning grok-4-20-beta-0309-reasoning grok-4-20-reasoning grok-4-5 grok-4.20 grok-4.20-multi-agent-beta grok-4.20-reasoning grok-4.20-reasoning-beta grok-build-0.1 holo2-30b-a3b hy3-free interfaze-beta jp.amazon.nova-2-lite-v1:0 laguna-s-2.1-free laguna-xs-2.1 ling-3.0-flash-free mercury-2 mercury-2.5 mercury-3 minimax-latest minimax-m3 mistral-large-4 mistral-large-4-1t-a52b mistral-large-4-latest mistral-large-latest nemotron3-nano-30b nemotron3-omni-30b nova-2-lite-v1 nova-lite-2 o1 o1-pro o3 o3-mini o3-pro o4-mini openai-gpt-4o-mini openai-gpt-oss-120b openai-gpt-oss-20b openai-o1 openai-o3 openai-o3-mini openai.gpt-oss-120b openai.gpt-oss-120b-1:0 openai.gpt-oss-20b openai.gpt-oss-20b-1:0 openai.gpt-oss-safeguard-120b openai.gpt-oss-safeguard-20b sarvam-105b seed-2-0-code seed-2-0-lite seed-2-0-mini seed-2-0-pro seed-2-1-turbo seed-2.0-lite seed-2.0-mini step-3-7-flash step-3.7-flash step-5-preview step-5-preview-free system.ai.gemini-4-carbon system.ai.gemini-4-neon text-prime text-standard umans-qwen3.6-35b-a3b us-gov.openai.gpt-oss-120b-1:0 us-gov.openai.gpt-oss-20b-1:0 us.amazon.nova-2-lite-v1:0 us.anthropic.claude-opus-4-5-20251101-v1:0 zai-org-glm-4.6 zai-org-glm-4.7"),
    ("low medium high max", "ampersand-v0.1 anthropic--claude-4.6-opus anthropic--claude-4.6-sonnet anthropic-claude-4.6-sonnet anthropic-claude-opus-4.5 anthropic-claude-opus-4.6 anthropic-claude-opus-4.7 anthropic-claude-opus-4.8 anthropic.claude-opus-4-6-v1 anthropic.claude-sonnet-4-6 au.anthropic.claude-opus-4-6-v1 au.anthropic.claude-sonnet-4-6 claude-opus-4-6 claude-opus-4-6-think claude-opus-4-6@default claude-opus-latest claude-sonnet-4-6 claude-sonnet-4-6-think claude-sonnet-4-6@default databricks-claude-opus-4-6 databricks-claude-sonnet-4-6 databricks-gpt-5-6-sol duo-chat-opus-4-6 duo-chat-sonnet-4-6 ember-1-spot eu.anthropic.claude-opus-4-6-v1 eu.anthropic.claude-sonnet-4-6 fw-kimi-k3 fw-kimi-k3.1-pro global.anthropic.claude-opus-4-6-v1 global.anthropic.claude-sonnet-4-6 jp.anthropic.claude-sonnet-4-6 kimi-fast-latest kimi-k3-spot kimi-k3-us kimi-k3-us-spot kimi-k3.1-pro kimi-k3.1-pro-prime kimi-k3p1-pro kimi-k3p1-pro-spot kimi-k3p1-pro-ultrafast kimi-k3p1-pro-us kimi-k3p1-pro-us-spot orcacyber-glm-5.3-flash qwen3.8-max:thinking us.anthropic.claude-opus-4-6-v1 us.anthropic.claude-sonnet-4-6"),
    ("low medium high xhigh", "anthropic-claude-5-sonnet arrow-2 arrow-2-telos arrow-2.5 arrow-2.5-telos claude-fable-5-2-fast databricks-grok-4-6 databricks-grok-4-7 gemini-4-hydrogen gemini-4-hydrogen:low-cost gemini-4-neon gemini-4-neon-fast gemini-4-neon:low-cost global.xai.grok-4.6 global.xai.grok-4.7 glyph-cluster glyph-cluster:free gpt-5.1-codex-max gpt-5.2-codex gpt-5.3-codex-spark grok-4-6 grok-4-7 grok-4.20-multi-agent grok-4.20-multi-agent-0309 grok-4.5 grok-4.5:low-cost grok-4.6 grok-4.6:low-cost grok-4.7 grok-4.7:low-cost grok-latest muse-glimmer-1-5 muse-glimmer-1-5-30b muse-glimmer-1.5 muse-glimmer-1.5-30b muse-glimmer-30b muse-spark-open muse-spark-open-816b-a42b muse-spark-open-fp4 muse-spark-open-spot nvidia-nemotron-3.5-lightning-30b-a3b-bf16 nvidia-nemotron-3.5-super-vl-120b-a12b-nvfp4 openai-gpt-6-1-sol openai-gpt-6-astra openai-gpt-6.2-astra openai-gpt-6.2-sol system.ai.gemini-4-hydrogen us.xai.grok-4.6 us.xai.grok-4.7 xai.grok-4.6 xai.grok-4.7"),
    ("low medium high xhigh max", "agent-max amazon-ergo-1.0 anthropic--claude-4.7-opus anthropic--claude-4.8-opus anthropic-claude-5.5-haiku anthropic-claude-fable-5 anthropic-claude-fable-5.1 anthropic-claude-fable-5.2 anthropic-claude-opus-5 anthropic-claude-opus-5.5 anthropic-claude-opus-5.6 anthropic-claude-sonnet-5.5 anthropic-claude-sonnet-5.6 anthropic.claude-fable-5 anthropic.claude-fable-5-1 anthropic.claude-fable-5-2 anthropic.claude-haiku-5-5 anthropic.claude-opus-4-7 anthropic.claude-opus-4-8 anthropic.claude-opus-5 anthropic.claude-opus-5-5 anthropic.claude-sonnet-5 anthropic.claude-sonnet-5-5 au.anthropic.claude-haiku-5-5 au.anthropic.claude-opus-4-7 au.anthropic.claude-opus-4-8 au.anthropic.claude-opus-5 au.anthropic.claude-opus-5-5 au.anthropic.claude-sonnet-5 au.anthropic.claude-sonnet-5-5 beam beam-1.0 beam-1.0-501b-a23b beam-contributor beam-free bee-brood bee-buzz bee-comb bee-hive bee-swarm ca.anthropic.claude-haiku-5-5 ca.anthropic.claude-sonnet-5-5 cat-jam-free claude-fable-5 claude-fable-5-1 claude-fable-5-1:low-cost claude-fable-5-1@default claude-fable-5-2 claude-fable-5-2:low-cost claude-fable-5-2@default claude-fable-5.1 claude-fable-5.2 claude-fable-5.2-fast claude-fable-5:low-cost claude-fable-5@default claude-fable-latest claude-haiku-4-5 claude-haiku-4-5-20251001 claude-haiku-5-5 claude-haiku-5-5@default claude-haiku-5.5 claude-haiku-latest claude-opus-4-7 claude-opus-4-7-think claude-opus-4-7@default claude-opus-4-8 claude-opus-4-8-think claude-opus-4-8@default claude-opus-4.5:thinking claude-opus-4.6:thinking claude-opus-4.7:thinking claude-opus-4.8 claude-opus-4.8:thinking claude-opus-5 claude-opus-5-5 claude-opus-5-5-fast claude-opus-5-5:low-cost claude-opus-5-5@default claude-opus-5-6 claude-opus-5-6:low-cost claude-opus-5-6@default claude-opus-5-fast claude-opus-5.5 claude-opus-5.5-fast claude-opus-5.6 claude-opus-5@default claude-sonnet-4-5 claude-sonnet-4-5-20250929 claude-sonnet-4.5:thinking claude-sonnet-4.6:thinking claude-sonnet-5 claude-sonnet-5-5 claude-sonnet-5-5:low-cost claude-sonnet-5-5@default claude-sonnet-5-6 claude-sonnet-5-6:low-cost claude-sonnet-5-6@default claude-sonnet-5.5 claude-sonnet-5.5:thinking claude-sonnet-5.6 claude-sonnet-5:thinking claude-sonnet-5@default claude-sonnet-latest code-max databricks-claude-fable-5 databricks-claude-fable-5-1 databricks-claude-opus-4-7 databricks-claude-opus-4-8 databricks-claude-opus-5 databricks-claude-opus-5-5 databricks-claude-sonnet-5 databricks-claude-sonnet-5-5 databricks-gpt-6-astra duo-chat-fable-5 duo-chat-fable-5-1 duo-chat-gpt-6-1-sol duo-chat-gpt-6-astra duo-chat-haiku-5-5 duo-chat-opus-4-7 duo-chat-opus-4-8 duo-chat-opus-5 duo-chat-opus-5-5 duo-chat-sonnet-5 duo-chat-sonnet-5-5 ergo ergo-1.0 eu.anthropic.claude-fable-5-2 eu.anthropic.claude-haiku-5-5 eu.anthropic.claude-opus-4-7 eu.anthropic.claude-opus-4-8 eu.anthropic.claude-opus-5 eu.anthropic.claude-opus-5-5 eu.anthropic.claude-sonnet-5 eu.anthropic.claude-sonnet-5-5 flint-40b-free glm-5-turbo glm-5v-turbo global.anthropic.claude-fable-5 global.anthropic.claude-fable-5-1 global.anthropic.claude-fable-5-2 global.anthropic.claude-haiku-5-5 global.anthropic.claude-opus-4-7 global.anthropic.claude-opus-4-8 global.anthropic.claude-opus-5 global.anthropic.claude-opus-5-5 global.anthropic.claude-opus-5-6 global.anthropic.claude-sonnet-5 global.anthropic.claude-sonnet-5-5 global.anthropic.claude-sonnet-5-6 global.openai.gpt-6-astra global.openai.gpt-6.1-sol global.openai.gpt-6.2-astra global.openai.gpt-6.2-sol global.openai.gpt-6.3-astra global.zai.glm-5.3 gpt-6-1-sol gpt-6-2-astra gpt-6-2-sol gpt-6-3-astra gpt-6-astra gpt-6-astra-fast gpt-6-astra-healthcare gpt-6-astra-pro gpt-6-astra:low-cost gpt-6-astra:official gpt-6-luna-pro gpt-6-sol-pro gpt-6.1-sol gpt-6.1-sol-fast gpt-6.1-sol-healthcare gpt-6.1-sol-pro gpt-6.1-sol:low-cost gpt-6.1-terra-pro gpt-6.2-astra gpt-6.2-astra-fast gpt-6.2-astra-healthcare gpt-6.2-astra-pro gpt-6.2-astra:low-cost gpt-6.2-sol gpt-6.2-sol-fast gpt-6.2-sol-healthcare gpt-6.2-sol-pro gpt-6.2-sol:low-cost gpt-6.3-astra gpt-6.3-astra-fast gpt-6.3-astra-healthcare gpt-6.3-astra:low-cost gpt-astra-latest gpt-latest in.anthropic.claude-haiku-5-5 in.anthropic.claude-opus-5 in.anthropic.claude-sonnet-5 in.anthropic.claude-sonnet-5-6 inkling-small:peft:262144 jp.anthropic.claude-haiku-5-5 jp.anthropic.claude-opus-4-7 jp.anthropic.claude-opus-4-8 jp.anthropic.claude-opus-5-5 jp.anthropic.claude-sonnet-5-5 kimi-k2.7-code ll-alpha-free m3.1-flash m4 macaron-v1-tall macaron-v1.1-coding-venti macaron-v1.1-venti macaron-v1.1-venti-pro mai-code-2 mai-code-2-flash minimax-m2 minimax-m2.1 minimax-m2.1-lightning minimax-m2.5 minimax-m2.5-highspeed minimax-m2.7 minimax-m2.7-highspeed minimax-m3-1-flash minimax-m3.1-flash minimax-m3.1-flash-free minimax-m3.1-flash-preview minimax-m3p1-flash minimax-m3p1-flash-spot minimax-m4 minimax-m4-highspeed nemotron-3.5-super-120b-a12b openai-gpt-56-luna-pro openai-gpt-56-terra-pro openai-gpt-6-astra-pro openai-gpt-6.3-astra openai-gpt-61-sol openai-gpt-61-sol-ultrafast openai-gpt-62-astra openai-gpt-62-astra-pro openai-gpt-62-sol openai-gpt-62-sol-pro openai-gpt-63-astra openai.gpt-6-astra openai.gpt-6.1-sol openai.gpt-6.2-astra openai.gpt-6.2-sol openai.gpt-6.3-astra orcacyber-ergo-1.0 orcacyber-flash-1214 orcacyber-minimax-m3.1-flash reflection-beam space-bunny space-bunny-free step-5 system.ai.claude-fable-5-2 system.ai.claude-opus-5-6 system.ai.claude-sonnet-5-6 system.ai.gpt-6-2-astra system.ai.gpt-6-2-sol system.ai.gpt-6-3-astra text-max us.anthropic.claude-fable-5 us.anthropic.claude-fable-5-1 us.anthropic.claude-fable-5-2 us.anthropic.claude-haiku-5-5 us.anthropic.claude-opus-4-7 us.anthropic.claude-opus-4-8 us.anthropic.claude-opus-5 us.anthropic.claude-opus-5-5 us.anthropic.claude-opus-5-6 us.anthropic.claude-sonnet-5 us.anthropic.claude-sonnet-5-5 us.anthropic.claude-sonnet-5-6 us.openai.gpt-6-astra us.openai.gpt-6.1-sol us.openai.gpt-6.2-astra us.openai.gpt-6.2-sol us.openai.gpt-6.3-astra us.zai.glm-5.3 xpersona-frieren-coder xpersona-gpt-5.5"),
    ("low medium xhigh", "glimpse open-qwen-3.8-flash-next qwen3-8-max qwen3.8-2.4t-a95b qwen3.8-27b-fast qwen3.8-27b-uncensored qwen3.8-27b-uncensored-tee qwen3.8-27b:peft:262144 qwen3.8-27b:peft:262144:serving qwen3.8-flash qwen3.8-flash-free qwen3.8-flash-next qwen3.8-max qwen3.8-max-0902 qwen3.8-max-free"),
    ("max", "mimo-v2.6-flash-uncensored:thinking tinsel-alpha-free"),
    ("medium", "gpt-5.1-chat-latest gpt-5.2-chat-latest gpt-chat-latest nemotron-3.5-super"),
    ("medium high xhigh", "databricks-gpt-5-5-pro gpt-5-5-pro gpt-5.2-pro gpt-5.4-pro gpt-5.5-pro openai-gpt-5.4-pro openai-gpt-55-pro"),
    ("medium xhigh", "ternary-bonsai-2-27b"),
    ("minimal high", "gemini-3.1-flash-image gemini-3.1-flash-lite-image nano-banana-2-lite"),
    ("minimal low medium high", "databricks-gemini-3-1-flash-lite databricks-gemini-3-1-pro databricks-gemini-3-5-flash databricks-gemini-3-5-flash-lite databricks-gemini-3-flash deepseek-v4-flash-ga-260731 deepseek-v4-pro-ga-260813 doubao-seed-2-0-code-preview doubao-seed-2-0-lite-260428 doubao-seed-2-0-mini-260428 doubao-seed-2-0-pro doubao-seed-2.0-code duo-chat-gpt-5-mini gemini-3-5-flash-lite gemini-3-6-flash gemini-3-flash gemini-3-flash-preview gemini-3-flash-preview-thinking gemini-3.1-flash-lite gemini-3.1-flash-lite-preview gemini-3.1-flash-live-preview gemini-3.5-flash gemini-3.5-flash-lite gemini-3.5-flash-lite:low-cost gemini-3.5-flash-thinking gemini-3.6-flash gemini-flash-lite-latest gemini-omni-flash-preview gemini-robotics-er-2-preview glm-5-2-260617 gpt-5 gpt-5-mini gpt-5-nano openai-gpt-5 openai-gpt-5-mini openai-gpt-5-nano openai-gpt-5.2 openai-gpt-5.2-pro rosedale-1 seed-2-0-code-preview-260328 seed-2-0-lite-260428 seed-2-0-mini-260428 seed-2-0-pro-260328 sonar-deep-research sonar-reasoning-pro"),
    ("minimal low medium high max", "inkling-2-small:tee inkling-small:thinking"),
    ("minimal low medium high xhigh", "gemini-4-helium gemini-helium gpt-realtime-2 gpt-realtime-2.1 inkling:thinking muse-spark-1-1 muse-spark-1-2 muse-spark-1-2-contributor muse-spark-1.1 muse-spark-1.2 muse-spark-1.2-contributor muse-spark-1.2-contributor-free muse-spark-1.3-contributor muse-spark-1.3-contributor-free qwen3.8-max-prime"),
    ("minimal low medium high xhigh max", "crouton-alpha-free inkling-2-mini inkling-2-mini-spot inkling-2-mini-tee kimi-k2.7-code-highspeed lfm2.5-24b-a2b muse-ember muse-ember-1-0 muse-ember-1-1 muse-ember-1.0 muse-ember-1.1 muse-ember-1.1-free muse-spark-1-3 muse-spark-1-3-contributor muse-spark-1.3 muse-wonder muse-wonder-1-0 muse-wonder-1.0 seaglass-alpha-free tidepool-alpha-free"),
    ("minimal medium high", "gemini-nano-banana-2.1 gemini-nano-banana-3"),
    ("none", "ling-3.0-flash"),
    ("none high", "amazon-ergo-1.0-value claude-opus-4.1 command-a-plus deepseek-chat-v3.1 deepseek-v3.1-terminus deepseek-v3.2-exp deepseek-v4.1-flash-1017-abliterated:thinking deepseek-v4.1-flash-1214-uncensored:thinking doubao-seed-character gemma-4-26b-a4b gemma-4-26b-a4b-it:tee gemma-4-31b gemma-4-31b-agares-v1 gemma-4-31b-animus-v14.1 gemma-4-31b-assguard gemma-4-31b-claude-4.6-opus-reasoning-distilled gemma-4-31b-cognitive-unshackled gemma-4-31b-dark-gemistry gemma-4-31b-darkidol gemma-4-31b-fabled gemma-4-31b-garnetv2 gemma-4-31b-gembrain-uncensored-heretic gemma-4-31b-gembrain-x-core gemma-4-31b-isometry-rp gemma-4-31b-it gemma-4-31b-it:tee gemma-4-31b-k1-v5 gemma-4-31b-meromero gemma-4-31b-novelist gemma-4-31b-queen gemma-4-31b-sdft-heretic-rp gemma-4-31b-styletune gemma4-26b glm-4.5 glm-4.5-air glm-4.5v glm-4.6 glm-4.6-derestricted-v5 glm-4.6:thinking glm-4.6v glm-4.7 glm-5.1:tee glm-5.1:thinking google.gemma-4-26b-a4b google.gemma-4-31b google.gemma-4-e2b hy4 hy4-flash hy4-flash-free hy4-flash-spot hy4-preview hy4.1-flash ling-3.0-flash-fin ling-3.0-flash-sante ling-3.0-flash-vl ling-3.1-flash-1019 ling-3.2-air lingsante-3.1-air-vl longcat-2.5 magistral-medium-latest midm-k-3.0-pro mimo-v2.5-pro mimo-v2.6-flash-mopd mimo-v2.6-pro mimo-v2.6-pro-flex mimo-v2.6-pro-ultraspeed mistral-large-4-0 mistral-medium-2604 mistral-medium-3-5 mistral-medium-3.5 mistral-medium-3.5-128b mistral-medium-3.5:thinking mistral-medium-latest mistral-small-2603 mistral-small-4 mistral-small-4-119b-2603:thinking mistral-small-latest mistral4-119b mistralai--mistral-medium motif-3 nemotron-3-nano-omni-30b-a3b-reasoning:free nemotron-3.5-lightning nemotron-3.5-lightning-30b-a3b nemotron-3.5-lightning:free nemotron-3.5-lightning:thinking nemotron-3.5-super-vl nemotron-3.5-super-vl:free nemotron-3_5-lightning nex-ic north-mini-code-1-0 north-mini-code-1.0 north-mini-code-free orcacyber-mimo-flash perceptron-mk1 qwen3-14b qwen3-30b-a3b qwen3-32b qwen3.5-27b:tee qwen3.5-35b-a3b-fp8-dottxt qwen3.5-flash-02-23 qwen3.5-plus-02-15 qwen3.5-plus-20260420 qwen3.6-27b qwen3.6-27b:tee qwen3.6-35b qwen3.6-35b-a3b-fp8 qwen3.6-35b-flex qwen3.7-flash:thinking qwen3.7-max:thinking qwen3.7-plus:thinking qwen3.8-27b-uncensored-fast qwen3.8-max-vl-thinking qwen4-35b-a3b-unc-fast ripple-65b-preview ternary-bonsai-2-9b"),
    ("none high max", "abliterated-model-large databricks-glm-5-2 deepseek-v4-flash:thinking deepseek-v4-pro-20260423:thinking deepseek-v4-pro-fast kimi-k3.1-pro-us macaron-v1-venti morph-glm52-744b zai-org-glm-5-2"),
    ("none low", "superbot-fast"),
    ("none low high", "deepseek-chat doubao-seed-2.1-lite doubao-seed-2.1-pro dsv4 granite-4.2-8b hy3 hy3-202608 morph-kimik3-fast nemotron-3.5-super-vl-120b-a12b nvidia-nemotron-3-super-120b-a12b"),
    ("none low high max", "abliterated-model-large-flash abliterated-model-large-flash-v2 coze-2-2-turbo-261215 coze-2.2-turbo deepseek-4-1-flash-1017 deepseek-4-1-flash-1214 deepseek-latest deepseek-r1 deepseek-v4-1-flash-1017 deepseek-v4-1-flash-1017-ultrafast deepseek-v4-1-flash-1017-uncensored deepseek-v4-1-flash-1214 deepseek-v4-1-flash-1214-fast deepseek-v4-1-flash-1214-unrestricted deepseek-v4-1-flash-261214 deepseek-v4-1-flash-economy-261214 deepseek-v4-1-flash-fast deepseek-v4-1-flash-uncensored deepseek-v4-flash-0423 deepseek-v4-flash-0423:thinking deepseek-v4-flash-0731-fast deepseek-v4-flash-0731:thinking deepseek-v4-pro-0813:thinking deepseek-v4.1-flash deepseek-v4.1-flash-0910-uncensored deepseek-v4.1-flash-0910-uncensored:thinking deepseek-v4.1-flash-1017-abliterated-lossless-csf deepseek-v4.1-flash-1017-fast deepseek-v4.1-flash-1017-spot deepseek-v4.1-flash-1017-tl5 deepseek-v4.1-flash-1017-uncensored deepseek-v4.1-flash-1017-uncensored:thinking deepseek-v4.1-flash-1017:tee deepseek-v4.1-flash-1017:thinking deepseek-v4.1-flash-1214-fast deepseek-v4.1-flash-1214-spot deepseek-v4.1-flash-1214-uncensored deepseek-v4.1-flash-1214:tee deepseek-v4.1-flash-1214:thinking deepseek-v4.1-flash-abliterated deepseek-v4.1-flash-fast deepseek-v4.1-flash-ultra deepseek-v4.1-flash-value deepseek-v4.1-flash:thinking deepseekv4.1-flash-1017 deepseekv4.1-flash-1017-interactive deepseekv4.1-flash-1214 doubao-seed-2-2-turbo-261215 doubao-seed-2.2-turbo doubao-seed-evolving ember-1 ernie-light-dt-1.0-intl gemma4 k3 k3-256k kimi-for-coding kimi-k2.8-preview kimi-k3-fast-api kimi-k3.1-pro-obliterated kimi-k3.1-pro:tee kimi-k3:tee morph-dsv4flash morph-glm53-744b morph-glm53flash morph-kimik3 obliteratus-kimi-k3-1-pro orcacyber-flash-1.0 orcacyber-flash-1.0:thinking orcacyber-hy4 orcacyber-hy4-flash orcacyber-inkling-2-mini orcacyber-k3.1-pro orcacyber-ling-3.2-flash particle-1 qwen-flash superbot"),
    ("none low high xhigh", "morph-qwen4-35b-a3b qwen4-35b-a3b qwen4-35b-a3b-fp8 qwen4-35b-a3b:tee qwen4-max qwen4-max-spot"),
    ("none low high xhigh max", "databricks-deepseek-v4-1-flash-1017 databricks-deepseek-v4-1-flash-1017-fast databricks-deepseek-v4-1-flash-1214 databricks-deepseek-v4-1-flash-1214-fast deepseek-v4.1-flash-1214-abliterated:thinking deepseek-v4.1-flash-cyber deepseek-v4.1-flash-flex deepseek-v4.1-flash-speed morph-dsv41flash morph-dsv41flash-1017 morph-dsv41flash-1214 nw-flash nw-flash-flex"),
    ("none low medium", "nemotron-3-120b nemotron-3-super-120b-a12b nemotron3-super nvidia-nemotron-3-super-120b-a12b-fp8"),
    ("none low medium high", "cheap cyberheabsy databricks-gpt-5-1 databricks-gpt-5-2 deepseek-3.2 deepseek-v3.1 deepseek-v3.2 deepseek-v3.2-thinking deepseek-v4.1-flash-uncensored:thinking doubao-seed-2-0-pro-260215 doubao-seed-2-1-lite-260915 doubao-seed-2-1-pro-260628 doubao-seed-2-1-pro-260915 doubao-seed-2-1-turbo-260628 doubao-seed-character-260628 duo-chat-gpt-5-1 e2e echo ernie-5.5-flash-preview fast glm-4-7-flash:free glm-4.7-flash glm-4.7-flashx glm-5.2-fast google-gemma-4-26b-a4b-it google-gemma-4-31b-it gpt-5-1 gpt-5-2 gpt-5-4 gpt-5.1 gpt-5.1-2025-11-13 gpt-5.1-thinking gpt-5.1-thinking-fast grok-4-3 kimi-k2-6 kolibri-1 kolibri-1-tl5 ling-3.1-flash ling-3.2-flash mercury-2.5-preview mimo-v2-6-flash mimo-v2-6-pro mimo-v2.6-flash mimo-v2.6-flash-abliterated mimo-v2.6-flash-uncensored nemotron-3-5-lightning:free nemotron-3.5-lightning-free nemotron-nano-12b-v2-vl nemotron-nano-9b-v2 nvidia-nemotron-3-5-lightning-30b-a3b nvidia.nemotron-nano-3-30b nvidia.nemotron-super-3-120b olafangensan-glm-4.7-flash-heretic orcacyber-zero-1.5 orion-pro qwen-3-32b qwen-3.8-27b qwen3-5-35b-a3b qwen3-5-397b-a17b qwen3-6-27b qwen3-7-plus qwen3-8-flash qwen3.5-397b-a17b qwen35-122b-a10b qwen4-35b-a3b-abliterated qwen4-35b-a3b-uncensored seed-2.0-code seed-2.0-pro seed-2.1-turbo sensenova-6.8-flash-lite solar-mini-4-5-free solar-mini-4-5:thinking solar-pro-4-contributor:thinking solar-pro4:thinking step-3.7-flash:thinking synth synth-code xai.grok-4.3 xiaomi-mimo-v2-6-flash z-ai-glm-5v-turbo zdr"),
    ("none low medium high max", "claude-fable-5.1@eu claude-fable-5@eu claude-haiku-4-5@eu claude-haiku-4-5@us claude-haiku-5-5@apac claude-haiku-5-5@eu claude-haiku-5-5@us claude-opus-4-5@eu claude-opus-4-5@us claude-opus-4-6@eu claude-opus-4-7@eu claude-opus-4-8@apac claude-opus-4-8@eu claude-opus-4.6 claude-opus-5-5@apac claude-opus-5-5@eu claude-opus-5-5@us claude-opus-5-6@eu claude-opus-5@apac claude-opus-5@eu claude-opus-5@us claude-sonnet-4-5@eu claude-sonnet-4-5@us claude-sonnet-4-6@eu claude-sonnet-4-6@us claude-sonnet-4.6 claude-sonnet-5-5@apac claude-sonnet-5-5@eu claude-sonnet-5-5@us claude-sonnet-5-6@eu claude-sonnet-5@apac claude-sonnet-5@eu claude-sonnet-5@us databricks-kimi-k3-1-pro databricks-kimi-k3-1-pro-fast deepseek-v4-flash-0731@eu deepseek-v4.1-flash-1017@eu deepseek-v4.1-flash-1214-ultrafast deepseek-v4.1-flash-1214@eu deepseek-v4.1-flash-552b deepseek-v4.1-flash@eu devstral-latest devstral-latest@eu ergo-1.0@us gemini-3.1-flash-lite@eu gemini-3.5-flash-lite@eu gemini-3.5-flash@eu gemini-3.7-flash@eu gemini-3.8-flash@eu gemini-4-argon@eu gemini-4-carbon@eu gemini-4-hydrogen@eu gemini-4-hydrogen@us gemini-4-neon@eu gemini-4-neon@us glm-5-1 glm-5.2@eu glm-5.3-flash@apac glm-5.3-flash@eu glm-5.3@apac glm-5.3@eu glm-5.3@us glm-5.4@eu gpt-5-mini@eu gpt-5-nano@eu gpt-5.1@eu gpt-5.4@eu gpt-5.4@us gpt-5.5@eu gpt-5.5@us gpt-5.6-luna@eu gpt-5.6-luna@us gpt-5.6-sol@apac gpt-5.6-sol@eu gpt-5.6-sol@us gpt-5.6-terra@eu gpt-5.6-terra@us gpt-5@eu gpt-6-astra@us gpt-6-luna@eu gpt-6-luna@us gpt-6-sol@eu gpt-6-sol@us gpt-6.1-sol@eu gpt-6.1-sol@us gpt-6.1-terra@eu gpt-6.1-terra@us gpt-6.2-astra@eu gpt-6.2-astra@us gpt-6.2-sol@eu gpt-6.2-sol@us gpt-6.3-astra@eu kimi-k2.5@eu kimi-k2.6@eu kimi-k2.7-code@eu kimi-k3.1-pro-flex kimi-k3.1-pro-highspeed@us kimi-k3.1-pro@eu kimi-k3@apac kimi-k3@eu kimi-k3@us mimo-v2.5 minimax-m3@eu mistral-large-4@eu mistral-medium-latest@eu mistral-small-2603@eu nemotron-3-nano-omni nemotron-3-nano-omni-30b-a3b-reasoning nemotron-lightning-3.5-30b-a3b nw-large nw-large-flex qwen3-5-122b-a10b qwen3-5-27b qwen3-5-4b qwen3-5-9b qwen3-6-35b-a3b qwen3-6-flash qwen3-6-plus qwen3-7-flash qwen3-7-max qwen3-8-max-0902 qwen3-8-omni-flash qwen3.5-2b qwen3.6 qwen3.8-flash-next@eu"),
    ("none low medium high xhigh", "databricks-gpt-5-3-codex duo-chat-gpt-5-2 duo-chat-gpt-5-3-codex duo-chat-gpt-5-4 duo-chat-gpt-5-4-mini duo-chat-gpt-5-4-nano duo-chat-gpt-5-5 gpt-5-4-mini gpt-5-5 gpt-5.2 gpt-5.2-fast gpt-5.3-codex gpt-5.3-codex-fast gpt-5.4 gpt-5.4-fast gpt-5.4-mini gpt-5.4-mini-fast gpt-5.4-nano gpt-5.5 gpt-5.5-fast gpt-5.5:low-cost grok-4.3 mimo-v2.6-flash-rl mimo-v2.6-pro-rl openai-gpt-5.3-codex openai-gpt-5.4 openai-gpt-5.4-mini openai-gpt-5.4-nano openai-gpt-5.5 openai-gpt-52 openai-gpt-53-codex openai-gpt-54 openai-gpt-54-mini openai-gpt-55 openai-gpt-6-luna openai-gpt-6-sol openai.gpt-5.4 openai.gpt-5.5 qwen-4-max us.openai.gpt-5.4 us.openai.gpt-5.5"),
    ("none low medium high xhigh max", "amazon-ergo claude-code claude-opus-4.7 claude-opus-4.8-fast databricks-gpt-6-1-sol databricks-gpt-6-1-terra databricks-gpt-6-luna databricks-gpt-6-sol duo-chat-gpt-5-6-luna duo-chat-gpt-5-6-sol duo-chat-gpt-5-6-terra duo-chat-gpt-6-luna duo-chat-gpt-6-sol global.moonshotai.kimi-k3.1 global.openai.gpt-5.6-luna global.openai.gpt-5.6-sol global.openai.gpt-5.6-terra global.openai.gpt-6-luna global.openai.gpt-6-sol global.openai.gpt-6.1-terra gpt-5-6-luna gpt-5-6-sol gpt-5-6-terra gpt-5.6 gpt-5.6-luna gpt-5.6-luna-fast gpt-5.6-luna-pro gpt-5.6-sol gpt-5.6-sol-fast gpt-5.6-sol-pro gpt-5.6-sol:low-cost gpt-5.6-sol:official gpt-5.6-terra gpt-5.6-terra-fast gpt-5.6-terra-pro gpt-5.6-terra:low-cost gpt-6-1-terra gpt-6-luna gpt-6-luna-fast gpt-6-luna-healthcare gpt-6-luna:low-cost gpt-6-sol gpt-6-sol-fast gpt-6-sol:low-cost gpt-6.1-terra gpt-6.1-terra-fast gpt-6.1-terra-healthcare gpt-6.1-terra:low-cost gpt-daybreak-blue-latest gpt-daybreak-red-latest gpt-luna-latest gpt-terra-latest in.moonshotai.kimi-k3.1 in.openai.gpt-5.6-luna in.openai.gpt-5.6-terra inkling-2-mini:peft:262144 inkling-2-mini:peft:262144:serving inkling-2-small:peft:262144 inkling-2-small:peft:262144:serving kimi-k3-fast morph-ergo openai-gpt-5.6-luna openai-gpt-5.6-sol openai-gpt-5.6-terra openai-gpt-56-luna openai-gpt-56-sol openai-gpt-56-sol-pro openai-gpt-56-terra openai-gpt-6.1-terra openai-gpt-61-terra openai.gpt-5.6-luna openai.gpt-5.6-sol openai.gpt-5.6-terra openai.gpt-6-luna openai.gpt-6-sol openai.gpt-6.1-terra orcacyber-qwen4-35b-a3b qwen3.5-9b us.moonshotai.kimi-k3.1 us.openai.gpt-5.6-luna us.openai.gpt-5.6-sol us.openai.gpt-5.6-terra us.openai.gpt-6-luna us.openai.gpt-6-sol us.openai.gpt-6.1-terra"),
    ("none low medium xhigh", "apex daisyrose-27b glimpse-1.0 nw-small nw-small-flex orcacyber-qwen3.8-flash-next orion-plus-27.1 qwen-3-8-27b qwen-3.8-27b-flex qwen-max-latest qwen3-8-27b qwen3.8-27b qwen3.8-27b-fp8 qwen3.8-27b:tee qwen3.8-omni-flash qwen3p8-2p4t-a95b qwen3p8-max"),
    ("none medium", "nvidia-nemotron-3.5-super-vl-120b-a12b"),
    ("none medium high", "nemotron-3-ultra-550b-a55b nemotron-3-ultra-550b-a55b:free nemotron-3-ultra-nvfp4 nemotron-3-ultra-nvfp4-spot nvidia-nemotron-3-ultra-550b-a55b nvidia-nemotron-3-ultra-550b-a55b-bf16 nvidia-nemotron-3-ultra-550b-a55b-nvfp4 nvidia-nemotron-3.5-super-vl"),
    ("none medium high xhigh", "openai-gpt-54-pro"),
    ("none minimal high", "gemini-3.1-flash-image-preview"),
    ("none minimal low medium high", "glm-5.2-caveman glm-5.2-caveman-lite glm-5.2-caveman-ultra glm-5.2-honey glm-5.2-honey-lite glm-5.2-honey-ultra glm-5.2-ponytail glm-5.2-ponytail-lite glm-5.2-ponytail-ultra openai-gpt-5.1 ossington-4-1 ossington-5 perceptron-mk1.5"),
    ("none minimal low medium high max", "inkling inkling-2-mini:tee inkling-2-small-fast inkling-2-small-free inkling-small"),
    ("none minimal low medium high xhigh", "hemmingway-1 hemmingway-1.5 ling-3.0-flash:thinking nemotron-3.5-super-vl-free sonar"),
    ("none minimal low medium high xhigh max", "abliterated-model arlen-1 deepseek-v4.1-flash-1214-abliterated deepseek-v4.1-flash-1214-honey deepseek-v4.1-flash-latest dola-seed-2-1-turbo-260628 gemma-4-26b-a4b-it gemma4-31b glm-5 glm-5.1 glm-5.3-flash-honey glm-5.3-honey inkling-2-small kimi-k2.5 kimi-k2.6 kimi-k3.1-pro-cyber kimi-k3.1-pro-honey namazu particle-1:free qwen3.5-122b-a10b qwen3.5-27b qwen3.5-35b-a3b qwen3.5-flash qwen3.5-plus qwen3.6-35b-a3b qwen3.6-flash qwen3.6-plus qwen3.7-flash qwen3.7-max qwen3.7-plus qwen35-397b-a17b sakana-namazu solar-mini-4-5 solar-mini-4-5:free solar-mini-4.5 solar-mini4 solar-pro-4 solar-pro-4-contributor solar-pro4"),
];

/// Les exceptions d'un service, par nom d'hôte ; niveaux vides : inconnus chez lui.
#[rustfmt::skip]
#[allow(clippy::type_complexity)]
pub(crate) const HOST_EFFORTS: &[(&str, &[(&str, &str)])] = &[
    ("adzukiai.com", &[
        ("", "mimo-v2.5 mimo-v2.5-pro minimax-m3"),
        ("low high max", "deepseek-v4.1-flash kimi-k3.1-pro"),
        ("none minimal low medium high xhigh max", "doubao-seed-2.0-lite doubao-seed-2.1-pro"),
    ]),
    ("ai-gateway.helicone.ai", &[
        ("", "claude-haiku-4-5-20251001 claude-sonnet-4-5-20250929 deepseek-v3.1-terminus deepseek-v3.2 gemini-2.5-flash gemini-2.5-flash-lite gemini-2.5-pro glm-4.6 gpt-5.1-chat-latest grok-3-mini grok-4-1-fast-reasoning qwen3-30b-a3b qwen3-32b sonar"),
        ("low medium high", "gpt-5.1"),
    ]),
    ("ai.zenifra.com", &[
        ("", "zenifra/glm-5.1 zenifra/kimi-k2.5 zenifra/kimi-k2.7-code zenifra/qwen3.6-flash zenifra/qwen3.6-plus zenifra/qwen3.7-max zenifra/qwen3.7-plus"),
    ]),
    ("aigrow.gg", &[
        ("low high max", "kimi-k3.1-pro"),
        ("low medium high", "gemini-4-hydrogen"),
    ]),
    ("aistupidlevel.info", &[
        ("", "auto"),
    ]),
    ("api-gateway.merge.dev", &[
        ("", "amazon/ergo-1.0 amazon/nova-2-lite anthropic/claude-fable-5 anthropic/claude-fable-5-2 anthropic/claude-haiku-4-5-20251001 anthropic/claude-haiku-5-5 anthropic/claude-opus-4-8 anthropic/claude-opus-5-5 anthropic/claude-opus-5-6 anthropic/claude-sonnet-4-5-20250929 anthropic/claude-sonnet-5-5 anthropic/claude-sonnet-5-6 deepseek/deepseek-r1 deepseek/deepseek-r1-0528 deepseek/deepseek-v3.1 deepseek/deepseek-v3.2 deepseek/deepseek-v4-flash deepseek/deepseek-v4-flash-0731-fast deepseek/deepseek-v4-pro google/gemini-2.5-flash google/gemini-2.5-flash-lite google/gemini-2.5-pro google/gemini-3-pro-image google/gemini-3.1-flash-image google/gemini-3.5-flash-lite google/gemini-3.6-flash google/gemini-3.7-flash google/gemini-3.8-flash google/gemini-4-carbon google/gemini-4-hydrogen google/gemini-4-neon google/gemini-helium google/gemma-4-26b-a4b-it google/gemma-4-31b-it minimax/minimax-m2 minimax/minimax-m2.1 minimax/minimax-m2.5 minimax/minimax-m2.5-highspeed minimax/minimax-m2.7 minimax/minimax-m2.7-highspeed minimax/minimax-m3 mistral/magistral-medium-latest mistral/mistral-large-latest mistral/mistral-medium-latest mistral/mistral-small-latest moonshot/kimi-k2.5 moonshot/kimi-k2.6 moonshot/kimi-k2.7-code moonshot/kimi-k2.7-code-highspeed nvidia/nemotron-nano-9b-v2 openai/gpt-5.1-chat-latest openai/gpt-5.2-chat-latest openai/gpt-oss-120b openai/gpt-oss-20b openai/gpt-oss-safeguard-120b openai/gpt-oss-safeguard-20b qwen/qwen-flash qwen/qwen3-30b-a3b qwen/qwen3-32b qwen/qwen3.5-122b-a10b qwen/qwen3.5-27b qwen/qwen3.5-35b-a3b qwen/qwen3.5-397b-a17b qwen/qwen3.5-9b qwen/qwen3.5-flash qwen/qwen3.5-plus qwen/qwen3.6-27b qwen/qwen3.6-35b-a3b qwen/qwen3.6-flash qwen/qwen3.6-plus qwen/qwen3.7-max qwen/qwen3.7-plus qwen/qwen3.8-2.4t-a95b qwen/qwen3.8-27b qwen/qwen3.8-flash qwen/qwen3.8-max sakana/sakana-namazu thinkingmachines/inkling xai/grok-4.3 xai/grok-build-0.1 zai/glm-4.5 zai/glm-4.5-air zai/glm-4.5v zai/glm-4.6 zai/glm-4.7 zai/glm-4.7-flash zai/glm-4.7-flashx zai/glm-5 zai/glm-5-turbo zai/glm-5.1 zai/glm-5.2"),
        ("low high max", "moonshot/kimi-k3.1-pro"),
        ("low medium high", "xai/grok-4.5"),
        ("low medium high xhigh", "openai/o4-mini"),
        ("minimal low medium high", "google/gemini-flash-latest"),
        ("minimal low medium high xhigh", "xai/grok-4.7"),
        ("none low medium high", "nvidia/nemotron-3.5-lightning-30b-a3b"),
        ("none low medium high max", "deepseek/deepseek-v4-flash-0731 deepseek/deepseek-v4-pro-0423"),
        ("none minimal low medium high xhigh max", "deepseek/deepseek-v4-flash-0423 deepseek/deepseek-v4-pro-0813 deepseek/deepseek-v4.1-flash deepseek/deepseek-v4.1-flash-1017 deepseek/deepseek-v4.1-flash-1214 moonshot/kimi-k3"),
    ]),
    ("api-inference.modelscope.cn", &[
        ("", "qwen/qwen3.5-122b-a10b qwen/qwen3.5-27b qwen/qwen3.5-35b-a3b qwen/qwen3.5-397b-a17b"),
        ("low high xhigh", "qwen/qwen4-35b-a3b"),
        ("low medium xhigh", "qwen/qwen3.8-27b"),
    ]),
    ("api-sherlock.cloudferro.com", &[
        ("low high", "zai-org/glm-5.3"),
    ]),
    ("api.302.ai", &[
        ("", "claude-haiku-4-5 claude-haiku-4-5-20251001 claude-sonnet-4-5-20250929 claude-sonnet-4-6 deepseek-v3.2 deepseek-v3.2-thinking deepseek-v4.1-flash-1214 gemini-2.5-flash gemini-2.5-pro gemini-3-flash-preview gemini-3-pro-image-preview gemini-3-pro-preview gemini-3.1-flash-image-preview gemini-3.5-flash-thinking glm-4.5 glm-4.5v glm-4.6 glm-4.6v glm-4.7 glm-5 glm-5-turbo glm-5.1 glm-5v-turbo grok-4-1-fast-reasoning kimi-k2.5 kimi-k2.6 kimi-k2.7-code minimax-m2 minimax-m2.1 minimax-m2.5 minimax-m2.7 minimax-m3 qwen3-30b-a3b qwen3.5-35b-a3b qwen3.5-plus qwen3.6-35b-a3b qwen3.6-flash qwen3.6-plus qwen3.7-max qwen3.7-plus"),
        ("low", "qwen3.8-omni-flash"),
        ("low high xhigh", "qwen4-max"),
        ("low medium high", "grok-4.5"),
        ("none low high max", "kimi-k3.1-pro"),
        ("none low medium high", "grok-4.3"),
    ]),
    ("api.abliteratedllm.dev", &[
        ("low medium high max", "ember-1 kimi-k3 kimi-k3-fast"),
        ("none low medium xhigh", "qwen3.8-2.4t-a95b qwen3.8-max"),
    ]),
    ("api.above.dev", &[
        ("", "mimo-v2.6-flash mimo-v2.6-pro mimo-v2.6-pro-ultraspeed qwen3.8-max"),
        ("high max", "deepseek-v4-pro glm-5.3-flash"),
        ("low high max", "deepseek-v4.1-flash"),
        ("none high max", "glm-5.2 glm-5.2-fast"),
    ]),
    ("api.ai.50x.energy", &[
        ("none low high max", "deepseek-ai/deepseek-v4.1-flash-1017"),
    ]),
    ("api.aiand.com", &[
        ("low high max", "moonshotai/kimi-k3.1-pro"),
        ("max", "amazon-fmr/ergo"),
        ("none high max", "deepseek-ai/deepseek-v4-pro-0813"),
        ("none low high xhigh max", "deepseek-ai/deepseek-v4.1-flash-1017 deepseek-ai/deepseek-v4.1-flash-1214"),
    ]),
    ("api.aimlapi.com", &[
        ("", "anthropic/claude-haiku-4.5 anthropic/claude-sonnet-4.5 google/gemini-3.1-pro-preview google/gemma-4-26b-a4b-it google/gemma-4-31b-it perplexity/sonar z-ai/glm-4.5v z-ai/glm-4.6v z-ai/glm-4.7-flash z-ai/glm-5-turbo z-ai/glm-5v-turbo"),
        ("high", "mistralai/mistral-medium-3-5 sakana/fugu-max sakana/fugu-ultra sakana/fugu-ultra-v2 zhipu/glm-5.2"),
        ("low high max", "deepseek/deepseek-v4.1-flash"),
        ("low medium", "alibaba/qwen3.8-2.4t-a95b alibaba/qwen3.8-27b alibaba/qwen3.8-flash alibaba/qwen3.8-max"),
        ("low medium high", "google/gemini-3.1-flash-lite-preview meta/muse-glimmer-30b meta/muse-spark-1.1 meta/muse-spark-1.2 meta/muse-spark-1.3 openai/gpt-5.1-codex-max openai/gpt-6.1-sol openai/gpt-6.1-terra thinkingmachines/inkling thinkingmachines/inkling-small"),
        ("low medium high max", "anthropic/claude-sonnet-4.6"),
        ("medium high", "openai/gpt-5.2-pro openai/gpt-5.4-pro openai/gpt-5.5-pro"),
        ("minimal low medium high", "perceptron/perceptron-mk1.5"),
        ("none low high", "deepseek/deepseek-v4-flash deepseek/deepseek-v4-flash-vision-exp deepseek/deepseek-v4-pro deepseek/deepseek-v4-pro-0813"),
        ("none low medium high", "openai/gpt-5-5 openai/gpt-5.3-codex openai/gpt-5.4-mini openai/gpt-5.4-nano openai/gpt-5.6-luna openai/gpt-5.6-luna-pro openai/gpt-5.6-sol openai/gpt-5.6-sol-pro openai/gpt-5.6-terra openai/gpt-5.6-terra-pro openai/gpt-6-luna openai/gpt-6-sol upstage/solar-pro4"),
        ("none low medium high xhigh max", "anthropic/claude-opus-4.8"),
    ]),
    ("api.aipowergrid.io", &[
        ("low medium", "gpt-oss-120b"),
    ]),
    ("api.ambient.xyz", &[
        ("", "google/gemma-4-26b-a4b-it minimax/minimax-m3 qwen/qwen3.6-27b qwen/qwen3.6-35b-a3b"),
        ("low medium xhigh", "qwen/qwen3.8-27b"),
    ]),
    ("api.ant-ling.com", &[
        ("", "ling-3.0-flash ling-3.0-flash-vl ling-3.1-flash ling-3.2-flash"),
    ]),
    ("api.anthropic.com", &[
        ("", "claude-haiku-4-5 claude-haiku-4-5-20251001"),
    ]),
    ("api.anyapi.ai", &[
        ("", "deepseek/deepseek-chat deepseek/deepseek-r1 deepseek/deepseek-v4-flash deepseek/deepseek-v4-pro google/gemini-2.5-flash google/gemini-2.5-flash-lite google/gemini-2.5-pro google/gemini-3-flash-preview google/gemini-3-pro-preview perplexity/sonar-reasoning-pro xai/grok-4.3"),
        ("low medium high", "anthropic/claude-haiku-4-5 anthropic/claude-opus-4-6 anthropic/claude-opus-4-7 anthropic/claude-sonnet-4-5 anthropic/claude-sonnet-4-6 openai/gpt-5 openai/gpt-5-mini openai/gpt-5.1 openai/gpt-5.2 openai/gpt-5.4"),
    ]),
    ("api.apiko.app", &[
        ("none low high max", "deepseek-v4-pro"),
    ]),
    ("api.arcee.ai", &[
        ("high max", "deepseek/deepseek-v4-pro-0813 deepseek/deepseek-v4.1-flash deepseek/deepseek-v4.1-flash-1017 zai-org/glm-5.3 zai-org/glm-5.3-flash"),
        ("low high max", "moonshotai/kimi-k3.1-pro"),
    ]),
    ("api.auriko.ai", &[
        ("", "glm-5.1"),
        ("low medium high", "grok-4.3"),
        ("low medium high xhigh max", "deepseek-v4-flash deepseek-v4-pro gemini-2.5-flash gemini-2.5-pro kimi-k2.5 kimi-k2.6"),
    ]),
    ("api.berget.ai", &[
        ("", "google/gemma-4-31b-it"),
        ("low high max", "moonshotai/kimi-k3.1-pro"),
    ]),
    ("api.cedarllm.com", &[
        ("", "qwen3.8-27b"),
    ]),
    ("api.cheapest-token.com", &[
        ("", "grok-4.6 grok-4.7 nemotron-3.5-super-vl"),
        ("low high xhigh max", "deepseek-v4.1-flash-1017"),
        ("low medium high xhigh", "gpt-6-astra gpt-6.1-sol"),
        ("low medium high xhigh max", "glm-5.3-flash"),
        ("none low high max", "deepseek-v4-pro-0813 kimi-k3"),
        ("none low medium high max", "qwen3.8-max"),
        ("none low medium high xhigh", "gpt-5.6-luna gpt-5.6-sol gpt-5.6-terra gpt-6-luna gpt-6-sol gpt-6.1-terra"),
    ]),
    ("api.cline.bot", &[
        ("", "cline-pass/kimi-k2.6 cline-pass/kimi-k2.7-code cline-pass/minimax-m3 cline-pass/qwen3.7-max cline-pass/qwen3.7-plus"),
        ("low high max", "cline-pass/kimi-k3.1-pro"),
        ("none high max", "cline-pass/deepseek-v4-pro cline-pass/glm-5.2"),
        ("none low high max", "cline-pass/deepseek-v4-flash cline-pass/deepseek-v4.1-flash-1017 cline-pass/kimi-k3"),
        ("none low medium high xhigh", "cline-pass/mimo-v2.6-flash cline-pass/mimo-v2.6-pro"),
        ("none low medium xhigh", "cline-pass/qwen3.8-max"),
    ]),
    ("api.cloudcode.one", &[
        ("", "kimi-k3.1-pro"),
        ("none low high max", "deepseek-v4-pro"),
    ]),
    ("api.commandcode.ai", &[
        ("", "claude-haiku-4-5-20251001 minimaxai/minimax-m2.5 minimaxai/minimax-m2.7 minimaxai/minimax-m3 moonshotai/kimi-k2.5 moonshotai/kimi-k2.6 moonshotai/kimi-k2.7-code moonshotai/kimi-k2.7-code-highspeed nvidia/nemotron-3-ultra-550b-a55b nvidia/nemotron-3.5-super-vl qwen/qwen3.6-plus qwen/qwen3.7-flash qwen/qwen3.7-max qwen/qwen3.7-plus qwen/qwen3.8-max-prime xiaomi/mimo-v2.6-flash xiaomi/mimo-v2.6-pro xiaomi/mimo-v2.6-pro-ultraspeed zai-org/glm-5"),
        ("high", "mistral/mistral-large-4 tencent/hy4 tencent/hy4-preview"),
        ("high max", "zai-org/glm-5.2-fast"),
        ("high xhigh", "sakana/fugu-ultra"),
        ("low high max", "deepseek/deepseek-v4.1-flash deepseek/deepseek-v4.1-flash-fast moonshotai/kimi-k3.1-pro"),
        ("low medium high", "google/gemini-3.1-flash-lite google/gemini-3.5-flash google/gemini-3.5-flash-lite google/gemini-3.6-flash inclusionai/ling-3.1-flash xai/grok-4.5"),
        ("low medium high max", "thinkingmachines/inkling thinkingmachines/inkling-small"),
        ("low medium high xhigh", "gpt-5.3-codex gpt-5.4 gpt-5.4-mini gpt-5.5 meta/muse-spark-1.1 meta/muse-spark-1.2"),
        ("low medium high xhigh max", "gpt-5.6-luna gpt-5.6-sol gpt-5.6-terra gpt-6-luna gpt-6-sol gpt-6.1-terra meta/muse-ember-1.1 meta/muse-spark-1.3 meta/muse-wonder-1.0"),
        ("low medium xhigh", "qwen/qwen3.8-27b qwen/qwen3.8-omni-flash"),
    ]),
    ("api.concentrate.ai", &[
        ("", "claude-haiku-4-5 claude-sonnet-4-5 deepseek-r1 deepseek-r1-0528 ergo-1.0 gemma-4-31b glm-4.5 glm-4.5v glm-4.6 glm-4.6v glm-4.7 glm-5 glm-5.1 gpt-oss-safeguard-20b kimi-k2-6 ling-3.1-flash ling-3.2-flash mimo-v2.6-flash mimo-v2.6-pro minimax-m2 minimax-m3 nemotron-3.5-super-vl qwen-flash qwen3-14b qwen3.5-122b-a10b qwen3.5-27b qwen3.5-35b-a3b qwen3.5-397b-a17b qwen3.5-9b qwen3.5-flash qwen3.5-plus qwen3.6-27b qwen3.6-35b qwen3.6-flash qwen3.6-plus qwen3.7-flash qwen3.7-max qwen3.7-plus"),
        ("high max", "ultramarine-1-flash"),
        ("low medium high", "nova-2-lite"),
        ("minimal low medium high max", "inkling-2-small"),
        ("none low high", "hy4"),
        ("none low high max", "deepseek-v4-1-flash deepseek-v4-flash-0731 deepseek-v4-flash-vision-exp deepseek-v4-pro deepseek-v4-pro-0813"),
        ("none low medium xhigh", "qwen3.8-flash qwen3.8-max"),
        ("none minimal low medium high max", "inkling-2-mini"),
    ]),
    ("api.confidential.ai", &[
        ("", "deepseek-ai/deepseek-v4-flash-0731"),
    ]),
    ("api.cortecs.ai", &[
        ("", "gemma-4-26b-a4b-it gemma-4-31b-it glm-4.7-flash kimi-k2.6 kimi-k2.7-code kimi-k3.1-pro minimax-m2 minimax-m2.1 minimax-m2.5 minimax-m3 mistral-medium-3.5 mistral-small-2603 nova-2-lite qwen3-32b qwen3.5-397b-a17b qwen3.5-9b qwen3.6-27b qwen3.6-35b-a3b"),
        ("high", "hy4-flash hy4.1-flash"),
        ("low medium high", "claude-haiku-4-5 claude-haiku-5.5 claude-opus-5 claude-opus-5.5 claude-sonnet-5 claude-sonnet-5.5 deepseek-v4-flash-0731 deepseek-v4-pro deepseek-v4.1-flash deepseek-v4.1-flash-1017 deepseek-v4.1-flash-1214 gemini-3.1-flash-lite gemini-3.5-flash gemini-3.5-flash-lite gemini-3.6-flash gpt-5 gpt-5-mini gpt-5-nano gpt-5.1 gpt-5.4 gpt-5.6-luna gpt-5.6-sol gpt-5.6-terra gpt-6-astra gpt-6-luna gpt-6-sol gpt-6.1-sol gpt-6.1-terra gpt-6.2-astra gpt-6.2-sol gpt-6.3-astra"),
        ("low medium xhigh", "qwen3.8-27b"),
        ("minimal low medium high max", "inkling-2-small"),
    ]),
    ("api.crossmodel.ai", &[
        ("", "minimax/minimax-m3 qwen/qwen3.7-flash qwen/qwen3.7-max qwen/qwen3.7-plus z-ai/glm-5-turbo z-ai/glm-5.1 z-ai/glm-5.2"),
        ("low high max", "moonshot/kimi-k3.1-pro"),
        ("low high xhigh", "qwen/qwen4-max"),
        ("low medium high", "gemini/gemini-4-hydrogen gemini/gemini-4-neon x-ai/grok-4.5"),
        ("low medium high xhigh", "openai/gpt-6.2-astra openai/gpt-6.2-sol"),
        ("low medium high xhigh max", "deepseek/deepseek-v4-pro deepseek/deepseek-v4.1-flash"),
        ("low medium xhigh", "qwen/qwen3.8-omni-flash"),
        ("minimal low medium high", "gemini/gemini-helium"),
        ("none low medium high", "x-ai/grok-4.3 xiaomi/mimo-v2.6-pro"),
    ]),
    ("api.deepinfra.com", &[
        ("", "deepseek-ai/deepseek-r1-0528 deepseek-ai/deepseek-v3.1 deepseek-ai/deepseek-v3.2 google/gemma-4-26b-a4b-it google/gemma-4-31b-it inclusionai/ling-3.2-flash inclusionai/lingsante-3.1-air-vl minimaxai/minimax-m3 moonshotai/kimi-k2.6 qwen/qwen3-14b qwen/qwen3-30b-a3b qwen/qwen3-32b qwen/qwen3.5-27b qwen/qwen3.5-35b-a3b qwen/qwen3.5-397b-a17b qwen/qwen3.5-9b qwen/qwen3.6-27b qwen/qwen3.6-35b-a3b qwen/qwen3.7-max qwen/qwen3.8-flash qwen/qwen3.8-max xiaomimimo/mimo-v2.6-flash xiaomimimo/mimo-v2.6-pro zai-org/glm-4.6 zai-org/glm-4.7"),
        ("low medium xhigh", "qwen/qwen3.8-27b radixark/daisyrose-27b"),
        ("none low high max", "deepseek-ai/deepseek-v4-flash-vision-exp deepseek-ai/deepseek-v4.1-flash-1017 deepseek-ai/deepseek-v4.1-flash-1214 moonshotai/kimi-k3 moonshotai/kimi-k3.1-pro"),
        ("none low high xhigh max", "deepseek-ai/deepseek-v4.1-flash"),
        ("none minimal low medium high max", "thinkingmachines/inkling-2-mini thinkingmachines/inkling-2-small"),
    ]),
    ("api.dinference.com", &[
        ("", "glm-4.7 glm-5 gpt-oss-120b"),
    ]),
    ("api.doubleword.ai", &[
        ("none high max", "zai-org/glm-5.2-fp8"),
        ("none low high max", "deepseek-ai/deepseek-v4-flash-0731 deepseek-ai/deepseek-v4-pro-0813 deepseek-ai/deepseek-v4.1-flash-1017 moonshotai/kimi-k3 moonshotai/kimi-k3.1-pro zai-org/glm-5.3 zai-org/glm-5.3-flash"),
    ]),
    ("api.edenai.run", &[
        ("", "deepseek-chat deepseek-r1 deepseek-r1-0528 gemini-3-pro-image-preview glm-4.6 glm-4.6v glm-4.7 glm-4.7-flash glm-5 glm-5-turbo glm-5.1 glm-5v-turbo kimi-k2.5 kimi-k2.6 kimi-k2.7-code kimi-k2.7-code-highspeed minimax-m2 minimax-m2.1 minimax-m2.5 minimax-m2.7 minimax-m3 sonar"),
        ("low high max", "kimi-k3.1-pro"),
        ("minimal low medium high max", "inkling-2-small"),
        ("none high max", "glm-5.2"),
        ("none low high", "hy4 hy4-preview"),
        ("none low high max", "deepseek-v4-flash deepseek-v4-flash-0731 deepseek-v4-flash-vision-exp deepseek-v4-pro deepseek-v4-pro-0813 deepseek-v4.1-flash-1017"),
        ("none low medium high", "claude-opus-4.5"),
        ("none low medium high xhigh max", "claude-haiku-5.5 claude-opus-4.8 claude-opus-5 claude-sonnet-5"),
        ("none low medium xhigh", "qwen3.8-flash qwen3.8-max qwen3.8-max-0902"),
        ("none minimal low medium high", "gemini-3.1-flash-lite-preview"),
        ("none minimal low medium high max", "inkling-2-mini"),
    ]),
    ("api.empiriolabs.ai", &[
        ("", "deepseek-v4-1-flash-1214 mimo-v2-6-flash mimo-v2-6-pro minimax-m3 mistral-small-4"),
        ("low high xhigh", "qwen4-max"),
        ("low medium high max", "kimi-k3-1-pro muse-glimmer-30b"),
        ("minimal low medium high xhigh", "muse-spark-1-3"),
        ("none low medium high max", "deepseek-v4-1-flash-1017 deepseek-v4-flash-0731 deepseek-v4-pro deepseek-v4-pro-0813 gemma-4-26b-a4b kimi-k2-6 qwen3-5-35b-a3b qwen3-5-397b-a17b qwen3-6-27b qwen3-7-plus qwen3-8-flash qwen3-8-max qwen4-35b-a3b"),
        ("none minimal low medium high xhigh max", "glm-5-2"),
    ]),
    ("api.engy.ai", &[
        ("", "ergo-1.0 kimi-k3 kimi-k3.1-pro qwen3.6-35b-a3b"),
        ("low high max", "deepseek-v4.1-flash"),
        ("low high xhigh", "qwen4-35b-a3b"),
        ("low medium xhigh", "qwen3.8-27b"),
    ]),
    ("api.entrim.ai", &[
        ("none low high max", "deepseek-ai/deepseek-v4.1-flash-1017 deepseek-ai/deepseek-v4.1-flash-1214"),
    ]),
    ("api.eu.munito.ai", &[
        ("none low high max", "deepseek-ai/deepseek-v4-flash deepseek-ai/deepseek-v4.1-flash-1017 deepseek-ai/deepseek-v4.1-flash-1214 munito/deepseek-v4.1-flash-1017-abliterated"),
    ]),
    ("api.ezkielyna.store", &[
        ("", "command-a-plus qwen3.7-plus"),
        ("low high max", "deepseek-v4.1-flash"),
    ]),
    ("api.fireworks.ai", &[
        ("low medium high max", "accounts/fireworks/models/ember-1 accounts/fireworks/models/kimi-k3 accounts/fireworks/routers/kimi-k3-fast accounts/fireworks/routers/kimi-latest"),
    ]),
    ("api.fortytwo.network", &[
        ("none low xhigh", "nvidia/nemotron-3.5-super-vl"),
    ]),
    ("api.friendli.ai", &[
        ("", "google/gemma-4-31b-it"),
    ]),
    ("api.gmi-serving.com", &[
        ("", "anthropic/claude-opus-4.6 anthropic/claude-sonnet-4.6 deepseek-ai/deepseek-v4-flash deepseek-ai/deepseek-v4-pro minimaxai/minimax-m2.7 minimaxai/minimax-m3 moonshotai/kimi-k2.6 moonshotai/kimi-k2.7-code-highspeed qwen/qwen3.7-max qwen/qwen3.8-flash qwen/qwen3.8-max"),
        ("low medium high xhigh max", "anthropic/claude-opus-4.7"),
    ]),
    ("api.greenpt.ai", &[
        ("", "glm-5.1"),
        ("none minimal low medium high", "deepseek-v4-flash-0731 deepseek-v4.1-flash gemma4 glm-5.2 kimi-k2.6 kimi-k2.7-code kimi-k3 minimax-m2.5 minimax-m3 qwen3.5-397b-a17b qwen3.6-35b-a3b"),
        ("none minimal low medium high xhigh max", "deepseek-v4.1-flash-1017 deepseek-v4.1-flash-1214 glm-5.3 glm-5.3-flash kimi-k3.1-pro"),
    ]),
    ("api.groq.com", &[
        ("none low medium high", "qwen/qwen3.8-27b"),
    ]),
    ("api.hpc-ai.com", &[
        ("", "moonshotai/kimi-k2.7-code"),
        ("high max", "deepseek/deepseek-v4-flash deepseek/deepseek-v4-pro"),
        ("low medium high", "anthropic/claude-opus-4.7"),
        ("none low medium high", "openai/gpt-5.5"),
    ]),
    ("api.hubris.pw", &[
        ("", "anthropic/claude-haiku-4.5 anthropic/claude-opus-4.1 anthropic/claude-opus-4.5 anthropic/claude-sonnet-4.5"),
        ("none low medium high xhigh max", "anthropic/claude-haiku-5.5 anthropic/claude-opus-4.8 anthropic/claude-opus-5 anthropic/claude-sonnet-5"),
    ]),
    ("api.impossibl.com", &[
        ("", "anthropic/claude-haiku-4-5 anthropic/claude-sonnet-4-5 deepseek/deepseek-v4-flash deepseek/deepseek-v4-pro fireworks/glm-5.2 google/gemini-2.5-flash google/gemini-2.5-flash-lite google/gemini-2.5-pro moonshotai/kimi-k3 qwen/qwen3.6-flash qwen/qwen3.7-max qwen/qwen3.7-plus zai/glm-4.5 zai/glm-4.5-air zai/glm-4.6 zai/glm-4.7 zai/glm-5 zai/glm-5-turbo zai/glm-5.1 zai/glm-5.2"),
        ("low medium high", "xai/grok-4.5"),
        ("none low medium high", "xai/grok-4.3"),
        ("none low medium high xhigh", "openai/gpt-5.6-luna openai/gpt-5.6-sol openai/gpt-5.6-terra"),
        ("none minimal low medium high xhigh", "thinkingmachines/inkling"),
    ]),
    ("api.inceptron.io", &[
        ("", "moonshotai/kimi-k2.6 moonshotai/kimi-k2.7-code"),
        ("low high xhigh max", "deepseek-ai/deepseek-v4.1-flash-1017 deepseek-ai/deepseek-v4.1-flash-1214"),
    ]),
    ("api.inco.ai", &[
        ("", "glm-5.3"),
    ]),
    ("api.inferall.ai", &[
        ("", "nvidia/nemotron-3.5-lightning-30b-a3b nvidia/nemotron-3.5-super-vl-120b-a12b"),
    ]),
    ("api.inference.boundless.network", &[
        ("", "mimo-v2.6-flash mimo-v2.6-pro minimax-m3 qwen3.6"),
        ("low high", "glm-5.3 glm-5.3-flash"),
        ("low medium", "qwen3.8-flash"),
        ("low medium high", "claude-fable-5.1 claude-opus-5.5"),
        ("none high", "glm-5.2"),
        ("none low high", "deepseek-v4-pro-0813 deepseek-v4.1-flash kimi-k3"),
        ("none low medium high", "claude-opus-5 gpt-5.6-luna gpt-5.6-sol gpt-6-luna gpt-6-sol"),
    ]),
    ("api.inference.crusoecloud.com", &[
        ("", "google/gemma-4-31b-it moonshotai/kimi-k2.6 nvidia/nemotron-3.5-lightning-30b-a3b nvidia/nvidia-nemotron-3-super-120b-a12b nvidia/nvidia-nemotron-3.5-super-vl zai/glm-5.1 zai/glm-5.2"),
        ("none low high max", "deepseek-ai/deepseek-v4.1-flash-1214 zai-org/glm-5.3"),
    ]),
    ("api.inference.wandb.ai", &[
        ("", "google/gemma-4-26b-a4b-it google/gemma-4-31b-it ibm-granite/granite-4.2-8b minimaxai/minimax-m3 moonshotai/kimi-k2.6 moonshotai/kimi-k2.7-code nvidia/nvidia-nemotron-3.5-super-vl-120b-a12b openai/gpt-oss-120b openai/gpt-oss-20b qwen/qwen3.6-35b-a3b qwen/qwen3.8-27b qwen/qwen4-35b-a3b zai-org/glm-5.2 zai-org/glm-5.3-flash"),
        ("low high max", "deepseek-ai/deepseek-v4.1-flash"),
        ("minimal low medium high xhigh max", "reflection/beam-1.0-501b-a23b"),
    ]),
    ("api.inferenceapis.com", &[
        ("", "minimaxai/minimax-m3 moonshotai/kimi-k2.7-code qwen/qwen3.8-flash"),
        ("low high max", "deepseek-ai/deepseek-v4.1-flash"),
    ]),
    ("api.inferris.ai", &[
        ("low high max", "kimi-k3.1-pro"),
    ]),
    ("api.infersia.com", &[
        ("", "xiaomi/mimo-v2.6-flash xiaomi/mimo-v2.6-pro"),
        ("none low high", "tencent/hy4-preview"),
        ("none low high max", "deepseek/deepseek-v4.1-flash-1017"),
    ]),
    ("api.infomaniak.com", &[
        ("", "google/gemma-4-31b-it moonshotai/kimi-k2.6"),
    ]),
    ("api.intelligence.io.solutions", &[
        ("", "deepseek-ai/deepseek-r1-0528"),
        ("none low medium high", "zai-org/glm-4.6"),
    ]),
    ("api.isoquant.ai", &[
        ("none low high", "deepseek-v4.1-flash-1017-fast"),
    ]),
    ("api.iteracompute.com", &[
        ("", "minimax/minimax-m3 moonshotai/kimi-k2.5 moonshotai/kimi-k2.6 moonshotai/kimi-k2.7-code"),
        ("low high max", "deepseek/deepseek-v4.1-flash"),
        ("low medium high xhigh", "openai/gpt-6-astra openai/gpt-6-luna openai/gpt-6.1-sol"),
    ]),
    ("api.jalapeno-cloud.ai", &[
        ("", "deepseek-v4-flash deepseek-v4-pro glm-5.1 glm-5.2 hy3 kimi-k2.5 kimi-k2.7-code kimi-k3 minimax-m3 qwen3.5-122b-a10b qwen3.5-27b qwen3.5-35b-a3b qwen3.5-397b-a17b"),
    ]),
    ("api.jiekou.ai", &[
        ("", "claude-haiku-4-5-20251001 claude-sonnet-4-5-20250929 grok-4-1-fast-reasoning minimax/minimax-m2.1 moonshotai/kimi-k2.5 zai-org/glm-4.5 zai-org/glm-4.5v zai-org/glm-4.7 zai-org/glm-4.7-flash"),
        ("low medium high", "gemini-3-flash-preview"),
    ]),
    ("api.keln.ai", &[
        ("", "amazon-fmr/ergo google/gemma-4-31b-it"),
        ("low high max", "moonshotai/kimi-k3.1-pro"),
        ("low medium high max", "minimaxai/minimax-m3.1-flash"),
        ("none low high max", "deepseek-ai/deepseek-v4-pro-0813 deepseek-ai/deepseek-v4.1-flash-1017 deepseek-ai/deepseek-v4.1-flash-1214"),
    ]),
    ("api.kilo.ai", &[
        ("", "deepseek/deepseek-chat openai/gpt-chat-latest openrouter/auto perplexity/sonar"),
        ("high", "amazon/ergo-1.0 google/gemini-3-pro-image minimax/minimax-m2.5 minimax/minimax-m2.7 moonshotai/kimi-k2.7-code openai/gpt-oss-safeguard-20b perplexity/sonar-deep-research perplexity/sonar-reasoning-pro"),
        ("low medium high", "x-ai/grok-4.5"),
        ("minimal low medium high max", "thinkingmachines/inkling-2-small"),
        ("minimal low medium high xhigh", "qwen/qwen3.8-max-0902"),
        ("minimal low medium high xhigh max", "subquadratic/subq-savant-1.5"),
        ("none high", "amazon/nova-2-lite-v1 anthropic/claude-haiku-4.5 anthropic/claude-opus-4.5 anthropic/claude-sonnet-4.5 bytedance-seed/seed-2-1-turbo deepseek/deepseek-v3.2 elorian/glimpse google/gemini-2.5-flash-lite google/gemma-4-26b-a4b-it inclusionai/ling-3.0-flash inclusionai/ling-3.1-flash inclusionai/ling-3.2-flash minimax/minimax-m2.1 minimax/minimax-m3 moonshotai/kimi-k2.5 moonshotai/kimi-k2.6 qwen/qwen3.5-122b-a10b qwen/qwen3.5-27b qwen/qwen3.5-35b-a3b qwen/qwen3.5-397b-a17b qwen/qwen3.5-9b qwen/qwen3.6-35b-a3b qwen/qwen3.6-flash qwen/qwen3.6-plus qwen/qwen3.7-flash qwen/qwen3.7-max qwen/qwen3.7-plus qwen/qwen3.8-flash qwen/qwen3.8-omni-flash sakana/sakana-namazu x-ai/grok-4.20 xiaomi/mimo-v2.6-flash z-ai/glm-4.7-flash z-ai/glm-5 z-ai/glm-5.1 z-ai/glm-5v-turbo"),
        ("none high xhigh", "deepseek/deepseek-v4-flash deepseek/deepseek-v4-pro z-ai/glm-5.2"),
        ("none low high", "tencent/hy4"),
        ("none low high max", "deepseek/deepseek-v4-flash-0731 deepseek/deepseek-v4-flash-vision-exp deepseek/deepseek-v4-pro-0813 deepseek/deepseek-v4.1-flash-1017 deepseek/deepseek-v4.1-flash-1017-ultrafast deepseek/deepseek-v4.1-flash-1214 moonshotai/kimi-k3 moonshotai/kimi-k3.1-pro paperinstruments/ultramarine-1-flash"),
        ("none low medium high", "deepseek/deepseek-v4.1-flash-fast google/gemini-2.5-flash google/gemini-2.5-pro moonshotai/kimi-k2.7-code-highspeed stepfun/step-5-preview x-ai/grok-4.3 z-ai/glm-5-turbo z-ai/glm-5.3-fast"),
        ("none low medium high max", "moonshotai/kimi-k3-fast"),
        ("none low medium high xhigh", "openai/gpt-5.4-image-2"),
        ("none low medium high xhigh max", "anthropic/claude-haiku-5.5 anthropic/claude-opus-4.8 anthropic/claude-opus-5 anthropic/claude-sonnet-5 openai/gpt-6-luna-pro openai/gpt-6-sol-pro"),
        ("none low medium xhigh", "qwen/qwen3.8-max"),
        ("none medium high", "nvidia/nemotron-nano-12b-v2-vl nvidia/nemotron-nano-9b-v2"),
        ("none medium xhigh", "prism-ml/ternary-bonsai-2-27b"),
        ("none minimal high", "google/gemini-3.1-flash-image google/gemini-3.1-flash-lite-image google/gemini-nano-banana-2.1 google/gemini-nano-banana-3"),
        ("none minimal low medium high", "bytedance-seed/seed-2.0-lite bytedance-seed/seed-2.0-mini google/gemini-3-flash google/gemini-3-flash-preview google/gemini-3.1-flash-lite google/gemini-3.1-flash-lite-preview"),
        ("none minimal low medium high max", "thinkingmachines/inkling-2-mini"),
        ("none minimal low medium high xhigh max", "particle-ai/particle-1"),
    ]),
    ("api.klavo.ru", &[
        ("", "qwen/qwen3.6-35b-a3b xiaomi/mimo-v2.6-pro"),
        ("low high max", "deepseek/deepseek-v4.1-flash"),
        ("low medium xhigh", "qwen/qwen3.8-27b"),
    ]),
    ("api.kunavo.com", &[
        ("", "claude-haiku-4-5"),
    ]),
    ("api.llmgateway.io", &[
        ("", "alibaba/qwen-flash auto canopywave/deepseek-v4-pro-0813 consensusprotocol/deepseek-v4.1-flash consensusprotocol/deepseek-v4.1-flash-1017 consensusprotocol/glm-5.3-flash-cybersecurity consensusprotocol/qwen4-35b-a3b deepinfra/deepseek-v3.2 deepseek-v3.2 deepseek-v4-pro-0813 deepseek-v4.1-flash-abliterated gemma-4-31b-it glm-4.5 glm-4.5-air glm-4.5v glm-4.6 glm-4.6v glm-4.7 glm-4.7-flashx glm-5.2-fast glm-5.3-fast glm-5.3-flash-cybersecurity greenference/qwen3-14b greenference/qwen3-30b-a3b greenference/qwen3.6-27b inference.net/deepseek-v4-flash kimi-k3.1-pro-abliterated mistral-large-4 mistral-medium-3-5 mistral-small-2603 mistral/mistral-large-4 mistral/mistral-medium-3-5 mistral/mistral-small-2603 morph/deepseek-v4.1-flash-abliterated morph/kimi-k3.1-pro-abliterated novita/glm-4.6 novita/glm-4.7 perplexity/sonar prime-intellect/gemma-4-31b-it qwen-flash qwen3-14b qwen3-30b-a3b qwen3-32b qwen3.6-27b runware/deepseek-v4.1-flash-1214 runware/deepseek-v4.1-flash-latest scx-ai-gp/glm-5.2-fast scx-ai-gp/glm-5.3-fast scx-ai/qwen3-32b sonar step-5 step-5-preview tencent/step-5-preview together-ai/glm-4.7 together-ai/kimi-k3 together-ai/kimi-k3.1-pro together-ai/minimax-m3.1-flash together-ai/step-5 zai/glm-4.5 zai/glm-4.5-air zai/glm-4.5v zai/glm-4.6 zai/glm-4.6v zai/glm-4.7 zai/glm-4.7-flashx"),
        ("high", "gemini-4-argon google-vertex/gemini-4-argon"),
        ("low high", "scx-ai-gp/glm-5.4"),
        ("low high max", "deepseek-v4.1-flash moonshot/kimi-k3.1-pro morph/deepseek-v4.1-flash"),
        ("low high xhigh", "prime-intellect/qwen4-35b-a3b"),
        ("low high xhigh max", "glm-5.3-flashx"),
        ("low medium high", "greenference/glm-5.3-flash"),
        ("low medium high max", "flexai/deepseek-v4-flash flexai/deepseek-v4.1-flash-1017"),
        ("low medium high xhigh", "azure/gpt-5.3-codex gpt-5.3-codex openai/gpt-5.3-codex"),
        ("low medium high xhigh max", "anthropic/claude-opus-4-5-20251101 anthropic/claude-sonnet-4-6 arrow-2 arrow-2-telos arrow-2.5 arrow-2.5-telos aws-bedrock/claude-opus-4-5-20251101 aws-bedrock/claude-sonnet-4-6 claude-opus-4-5-20251101 claude-sonnet-4-6 entrim/glm-5.3 entrim/glm-5.3-flash hetzner/glm-5.3 hetzner/glm-5.3-flash moonshot/kimi-k2.7-code-highspeed quiver/arrow-2 quiver/arrow-2-telos quiver/arrow-2.5 quiver/arrow-2.5-telos tencent/glm-5.1 tencent/glm-5.3 tencent/minimax-m3 vertex-anthropic/claude-opus-4-5-20251101 vertex-anthropic/claude-sonnet-4-6"),
        ("low medium xhigh", "consensusprotocol/qwen3.8-27b prime-intellect/qwen3.8-27b"),
        ("medium high", "gemini-4-carbon google-ai-studio/gemini-4-carbon google-vertex/gemini-4-carbon"),
        ("medium high max", "flexai/glm-5.2"),
        ("minimal low medium high", "vertex-openai/grok-4-6 vertex-openai/grok-4-7"),
        ("minimal low medium high max", "flexai/deepseek-v4-flash-0731 flexai/glm-5.3-flash flexai/minimax-m3.1-flash flexai/qwen4-35b-a3b vertex-openai/deepseek-v4.1-flash-1017"),
        ("minimal low medium high xhigh", "grok-4-6 grok-4-7 meta/muse-wonder-1.0 muse-wonder-1.0 vertex-openai/muse-spark-1.3 vertex-openai/muse-wonder-1.0"),
        ("minimal low medium high xhigh max", "alibaba/qwen3.8-2.4t-a95b baidu/kimi-k3 cerebras/inkling-2-small deepinfra/hy4 deepinfra/muse-glimmer-1.5 deepinfra/muse-glimmer-30b fireworks/muse-spark-open flexai/ergo-1.0 flexai/glm-5.4 flexai/muse-glimmer-1.5 muse-glimmer-1.5 muse-glimmer-30b muse-spark-open novita/step-3.7-flash step-3.7-flash tencent/kimi-k2.7-code together-ai/muse-glimmer-30b"),
        ("none high max", "deepinfra/deepseek-v4-pro deepseek/deepseek-v4-pro zai/glm-5.2"),
        ("none high xhigh max", "consensusprotocol/gemma-4-31b-it runware/deepseek-v4-flash"),
        ("none low high max", "deepinfra/deepseek-v4-flash-0731 deepinfra/deepseek-v4-flash-vision-exp deepseek-v4-flash-vision-exp deepseek/deepseek-v4.1-flash-1214 deepseek/deepseek-v4.1-flash-latest prime-intellect/deepseek-v4.1-flash-1017 prime-intellect/deepseek-v4.1-flash-1214 prime-intellect/deepseek-v4.1-flash-latest"),
        ("none low high xhigh max", "canopywave/glm-5.3-flash inference.net/deepseek-v4.1-flash-1017 inference.net/deepseek-v4.1-flash-1214 inference.net/deepseek-v4.1-flash-latest mistral/deepseek-v4.1-flash-1017 runware/deepseek-v4.1-flash-1017 sciforium/deepseek-v4.1-flash-1017 together-ai/deepseek-v4.1-flash together-ai/deepseek-v4.1-flash-1017"),
        ("none low medium high", "mimo-v2.6-pro-ultraspeed qwen4-max scx-ai-gp/deepseek-v4.1-flash scx-ai-gp/deepseek-v4.1-flash-1017 scx-ai-gp/deepseek-v4.1-flash-1214 scx-ai-gp/deepseek-v4.1-flash-latest scx-ai-gp/kimi-k3.1-pro scx-ai-gp/kimi-k3.1-pro-highspeed scx-ai-gp/qwen4-max xiaomi/mimo-v2.6-pro xiaomi/mimo-v2.6-pro-ultraspeed"),
        ("none low medium high max", "aws-bedrock/claude-opus-4-6 azure-anthropic/claude-opus-4-6 deepinfra/deepseek-v4-flash kimi-k3.1-pro-highspeed tencent/mimo-v2.6-flash tencent/mimo-v2.6-pro"),
        ("none low medium high xhigh", "novita/qwen3.8-27b together-ai/hy4"),
        ("none low medium high xhigh max", "anthropic/claude-haiku-5-5 anthropic/claude-opus-4-6 anthropic/claude-opus-4-7 anthropic/claude-opus-4-8 anthropic/claude-opus-5 anthropic/claude-sonnet-5 aws-bedrock/claude-haiku-5-5 aws-bedrock/claude-opus-4-7 aws-bedrock/claude-opus-4-8 aws-bedrock/claude-opus-5 aws-bedrock/claude-sonnet-5 aws-bedrock/kimi-k3 azure-anthropic/claude-opus-4-7 azure-anthropic/claude-opus-4-8 azure-anthropic/claude-opus-5 azure-anthropic/claude-sonnet-5 canopywave/glm-5.3 claude-haiku-5-5 claude-opus-4-6 claude-opus-4-7 claude-opus-4-8 claude-opus-5 claude-sonnet-5 entrim/deepseek-v4.1-flash-1017 fireworks/deepseek-v4.1-flash fireworks/deepseek-v4.1-flash-1017 fireworks/kimi-k3 fireworks/kimi-k3.1-pro flexai/deepseek-v4.1-flash-1214 flexai/deepseek-v4.1-flash-latest vertex-anthropic/claude-haiku-5-5 vertex-anthropic/claude-opus-4-6 vertex-anthropic/claude-opus-4-7 vertex-anthropic/claude-sonnet-5"),
        ("none minimal low medium high max", "prime-intellect/inkling-2-mini prime-intellect/inkling-2-small"),
        ("none minimal low medium high xhigh", "alibaba/glm-5 azure/gpt-5.1 gpt-5.1 hy3 openai/gpt-5.1 scx-ai-gp/kimi-k2.7-code tencent/hy3"),
        ("none minimal low medium high xhigh max", "alibaba/deepseek-v4-flash-0731 alibaba/deepseek-v4-pro alibaba/deepseek-v4.1-flash alibaba/deepseek-v4.1-flash-1017 alibaba/deepseek-v4.1-flash-1214 alibaba/glm-5.2 alibaba/kimi-k3 alibaba/kimi-k3.1-pro alibaba/kimi-k3.1-pro-prime alibaba/qwen3.8-27b alibaba/qwen3.8-flash alibaba/qwen3.8-omni-flash alibaba/qwen4-35b-a3b baidu/deepseek-v4-flash-0731 baidu/deepseek-v4-pro baidu/deepseek-v4.1-flash baidu/deepseek-v4.1-flash-1017 baidu/glm-5.2 baidu/glm-5.4 bytedance/deepseek-v4-flash-0731 bytedance/deepseek-v4-pro bytedance/glm-5.2 canopywave/deepseek-v4-flash-0731 canopywave/deepseek-v4.1-flash-1214 canopywave/glm-5.2 canopywave/kimi-k2.7-code canopywave/kimi-k3 canopywave/kimi-k3.1-pro canopywave/qwen3.8-flash cloudflare/deepseek-v4.1-flash-1017 cloudflare/deepseek-v4.1-flash-1214 consensusprotocol/deepseek-v4-flash consensusprotocol/deepseek-v4.1-flash-1214 consensusprotocol/deepseek-v4.1-flash-1214-uncensored corvex-ai/deepseek-v4.1-flash-1017 deepinfra/deepseek-v4.1-flash deepinfra/deepseek-v4.1-flash-1017 deepinfra/deepseek-v4.1-flash-1214 deepinfra/gemma-4-31b-it deepinfra/hy4-flash deepinfra/inkling-2-mini deepinfra/mimo-v2.6-flash deepinfra/mimo-v2.6-pro deepinfra/minimax-m3 deepinfra/nemotron-3.5-super-vl deepinfra/qwen4-35b-a3b deepseek-v4-flash-0731 deepseek-v4.1-flash-1017-ultrafast deepseek-v4.1-flash-1214 deepseek-v4.1-flash-1214-uncensored ergo-1.0 fireworks/deepseek-v4.1-flash-1017-ultrafast fireworks/hy4-flash fireworks/qwen3.8-2.4t-a95b glm-5.2 glm-5.3 glm-5.3-flash glm-5.4 hetzner/kolibri-1 hy4 hy4-flash hy4-preview inference.net/ergo-1.0 inference.net/inkling-2-mini inference.net/kimi-k3.1-pro inkling-2-mini kimi-k2.7-code kimi-k2.8-preview kimi-k3 kimi-k3.1-pro kimi-k3.1-pro-prime kolibri-1 luminal/deepseek-v4.1-flash mimo-v2.6-flash mimo-v2.6-pro minimax-m3 minimax-m3.1-flash minimax/minimax-m3 morph/deepseek-v4-flash-0731 morph/ergo-1.0 morph/glm-5.2 morph/glm-5.3 morph/glm-5.3-flash morph/kimi-k3 morph/kimi-k3.1-pro nemotron-3.5-super-vl novita/deepseek-v4-flash-0731 novita/deepseek-v4.1-flash novita/deepseek-v4.1-flash-1017 novita/glm-5.2 novita/kimi-k3 novita/qwen3.8-2.4t-a95b novita/qwen3.8-flash qwen3.8-2.4t-a95b qwen3.8-27b qwen3.8-flash qwen3.8-omni-flash qwen4-35b-a3b reka-ai/deepseek-v4.1-flash reka-ai/deepseek-v4.1-flash-1017 reka-ai/deepseek-v4.1-flash-1214 reka-ai/ergo-1.0 reka-ai/glm-5.3 reka-ai/glm-5.3-flash reka-ai/kimi-k3.1-pro runware/glm-5.2 runware/glm-5.3-flash runware/kimi-k3.1-pro scx-ai-gp/glm-5.2 scx-ai-gp/kimi-k3 tencent/deepseek-v4-pro tencent/deepseek-v4.1-flash tencent/deepseek-v4.1-flash-1214 tencent/glm-5.2 tencent/hy4 tencent/hy4-flash tencent/hy4-preview tencent/kimi-k2.8-preview tencent/kimi-k3 together-ai/deepseek-v4.1-flash-1214 together-ai/nemotron-3.5-super-vl"),
        ("xhigh max", "baidu/glm-5.3-flash fireworks/glm-5.3 fireworks/glm-5.3-flash tencent/glm-5.3-flash tencent/glm-5.3-flashx"),
    ]),
    ("api.logits.com", &[
        ("none low medium high max", "deepseek/deepseek-v4.1-flash moonshotai/kimi-k3.1-pro"),
    ]),
    ("api.longcat.chat", &[
        ("", "longcat-2.5"),
    ]),
    ("api.lowrouter.ai", &[
        ("", "auto/openai/gpt-oss-safeguard-120b auto/openai/gpt-oss-safeguard-20b"),
        ("low medium high", "auto/anthropic/claude-opus-4.6 auto/anthropic/claude-sonnet-4.6 auto/google/gemini-4-hydrogen auto/google/gemini-4-neon"),
        ("low medium high xhigh", "auto/anthropic/claude-fable-5 auto/anthropic/claude-fable-5.1 auto/anthropic/claude-haiku-5.5 auto/anthropic/claude-opus-4.7 auto/anthropic/claude-opus-4.8 auto/anthropic/claude-opus-5 auto/anthropic/claude-opus-5.5 auto/anthropic/claude-sonnet-5 auto/anthropic/claude-sonnet-5.5 auto/openai/gpt-6-astra auto/openai/gpt-6.1-sol"),
        ("minimal low medium high", "auto/google/gemini-2.5-flash-lite"),
        ("minimal low medium high xhigh", "auto/anthropic/claude-haiku-4.5 auto/anthropic/claude-opus-4.5"),
        ("none high", "auto/mistralai/mistral-large-4"),
        ("none low medium high xhigh", "auto/openai/gpt-5.6-luna auto/openai/gpt-5.6-sol auto/openai/gpt-5.6-terra auto/openai/gpt-6-luna auto/openai/gpt-6-sol auto/openai/gpt-6.1-terra"),
    ]),
    ("api.lyceum.technology", &[
        ("", "moonshotai/kimi-k2.7-code"),
        ("low high max", "moonshotai/kimi-k3.1-pro"),
        ("none low high max", "deepseek/deepseek-v4-flash-0731 deepseek/deepseek-v4.1-flash-1017 deepseek/deepseek-v4.1-flash-1214"),
        ("none low medium high xhigh max", "minimax/minimax-m3.1-flash"),
    ]),
    ("api.mallardai.co.uk", &[
        ("", "qwen/qwen3.6-35b-a3b"),
    ]),
    ("api.meganova.ai", &[
        ("", "deepseek-ai/deepseek-r1-0528 deepseek-ai/deepseek-v3.1 deepseek-ai/deepseek-v3.2 deepseek-ai/deepseek-v3.2-exp minimaxai/minimax-m2.1 minimaxai/minimax-m2.5 moonshotai/kimi-k2.5 qwen/qwen3.5-plus zai-org/glm-4.6 zai-org/glm-4.7 zai-org/glm-5"),
    ]),
    ("api.melious.ai", &[
        ("", "kimi-k2.6 kimi-k2.7-code"),
        ("none low high max", "deepseek-v4-flash-0731 deepseek-v4.1-flash-1017 deepseek-v4.1-flash-1214 kimi-k3.1-pro"),
    ]),
    ("api.minimax.cn", &[
        ("", "minimax-m2 minimax-m2.1 minimax-m2.5 minimax-m2.5-highspeed minimax-m2.7 minimax-m2.7-highspeed minimax-m3"),
    ]),
    ("api.minimax.io", &[
        ("", "minimax-m2 minimax-m2.1 minimax-m2.5 minimax-m2.5-highspeed minimax-m2.7 minimax-m2.7-highspeed minimax-m3"),
    ]),
    ("api.modelarts-maas.com", &[
        ("", "glm-5.1"),
        ("low high max", "deepseek-v4.1-flash"),
    ]),
    ("api.modeloracle.com", &[
        ("high max", "deepseek-v4-pro"),
        ("low medium high xhigh max", "claude-haiku-4.5"),
        ("minimal low medium high", "gpt-5.4 gpt-5.4-mini gpt-5.4-nano gpt-5.5"),
        ("none high xhigh", "glm-5.2"),
        ("none minimal low medium high xhigh max", "auto"),
    ]),
    ("api.modular.com", &[
        ("", "google/gemma-4-31b-it meta-models/muse-glimmer-30b minimax/minimax-m3 qwen/qwen3.8-27b"),
    ]),
    ("api.moneo.one", &[
        ("", "gpt-oss-120b"),
    ]),
    ("api.moonshot.ai", &[
        ("", "kimi-k2.6 kimi-k2.7-code kimi-k2.7-code-highspeed"),
        ("low high max", "kimi-k3.1-pro"),
    ]),
    ("api.moonshot.cn", &[
        ("", "kimi-k2.6 kimi-k2.7-code kimi-k2.7-code-highspeed"),
        ("low high max", "kimi-k3.1-pro"),
    ]),
    ("api.morphllm.com", &[
        ("", "auto"),
    ]),
    ("api.munito.ai", &[
        ("none low high max", "deepseek-ai/deepseek-v4-flash deepseek-ai/deepseek-v4.1-flash-1017 deepseek-ai/deepseek-v4.1-flash-1214 munito/deepseek-v4.1-flash-1017-abliterated"),
    ]),
    ("api.nan.builders", &[
        ("", "mimo-v2.6-flash"),
        ("low high max", "kimi-k3.1-pro"),
        ("minimal low medium high xhigh max", "glm5.3 glm5.3-flash"),
        ("none low high", "hy4"),
        ("none low high max", "deepseek-v4-pro"),
        ("none low medium high max", "gemma4"),
        ("none low medium xhigh", "qwen3.8-max"),
        ("none minimal low medium high xhigh max", "deepseek-v4-flash qwen3.8-flash"),
    ]),
    ("api.neuralwatt.com", &[
        ("none low high xhigh max", "deepseek-v4.1-flash"),
        ("none low medium high max", "kimi-k3.1-pro"),
        ("none low medium xhigh", "qwen-3.8-27b"),
        ("none max", "gemma-4-31b"),
    ]),
    ("api.novita.ai", &[
        ("", "deepseek/deepseek-r1-0528 inclusionai/ling-3.0-flash inclusionai/ling-3.0-flash-fin inclusionai/ling-3.0-flash-sante inclusionai/ling-3.0-flash-vl inclusionai/ling-3.1-flash minimax/minimax-m2.5 minimax/minimax-m2.7 minimax/minimax-m2.7-highspeed minimax/minimax-m3 moonshotai/kimi-k2.6 moonshotai/kimi-k2.7-code qwen/qwen3.5-122b-a10b qwen/qwen3.5-27b qwen/qwen3.5-35b-a3b qwen/qwen3.5-397b-a17b qwen/qwen3.6-35b-a3b qwen/qwen3.7-max xiaomimimo/mimo-v2.6-flash xiaomimimo/mimo-v2.6-pro zai-org/glm-4.5-air zai-org/glm-4.6 zai-org/glm-4.7 zai-org/glm-5 zai-org/glm-5.1"),
        ("low high max", "deepseek/deepseek-v4.1-flash moonshotai/kimi-k3.1-pro"),
        ("low medium high xhigh", "openai/gpt-6.2-astra openai/gpt-6.2-sol"),
        ("low medium xhigh", "qwen/qwen3.8-27b"),
        ("none high", "mindai/macaron-v1-tall tencent/hy3"),
        ("none high max", "zai-org/glm-5.2"),
        ("none low high max", "moonshotai/kimi-k3 zai-org/glm-5.3"),
        ("none low medium high xhigh", "openai/gpt-6.1-terra"),
        ("none low medium high xhigh max", "stepfun/step-5"),
    ]),
    ("api.ofox.ai", &[
        ("", "bailian/qwen-flash bailian/qwen3.5-flash bailian/qwen3.6-flash bailian/qwen3.7-max bailian/qwen3.7-plus bailian/qwen3.8-27b bailian/qwen3.8-flash google/gemini-2.5-flash google/gemini-2.5-flash-lite google/gemini-2.5-pro minimax/minimax-m2.5 minimax/minimax-m2.7 minimax/minimax-m3 moonshotai/kimi-k2.6 moonshotai/kimi-k2.7-code moonshotai/kimi-k2.7-code-highspeed moonshotai/kimi-k3 openai/gpt-5-nano qwen/qwen-flash qwen/qwen3.5-flash qwen/qwen3.6-flash qwen/qwen3.7-max qwen/qwen3.7-plus qwen/qwen3.8-27b qwen/qwen3.8-flash volcengine/doubao-seed-2.0-code volcengine/doubao-seed-2.0-pro volcengine/doubao-seed-2.1-pro volcengine/doubao-seed-character volcengine/doubao-seed-evolving z-ai/glm-4.7 z-ai/glm-4.7-flashx z-ai/glm-5 z-ai/glm-5-turbo z-ai/glm-5.1 z-ai/glm-5v-turbo"),
        ("high max", "deepseek/deepseek-v4-pro-0813"),
        ("low high max", "deepseek/deepseek-v4-flash-0423 deepseek/deepseek-v4.1-flash moonshotai/kimi-k3.1-pro"),
        ("low medium high", "x-ai/grok-4.5"),
        ("low medium high max", "anthropic/claude-sonnet-4.6"),
        ("low medium high xhigh max", "anthropic/claude-opus-4.7"),
        ("none low medium high", "x-ai/grok-4.3"),
    ]),
    ("api.openai-compat.model-serving.eu01.onstackit.cloud", &[
        ("", "openai/gpt-oss-20b qwen/qwen3.6-27b"),
    ]),
    ("api.openreason.app", &[
        ("", "moonshotai/kimi-k2.7-code"),
        ("none minimal low medium high xhigh max", "deepseek-ai/deepseek-v4-flash-0731"),
    ]),
    ("api.opper.ai", &[
        ("", "claude-fable-5 claude-fable-5-1 claude-haiku-4-5 claude-opus-4-5 claude-opus-4-6 claude-opus-4-7 claude-opus-4-8 claude-opus-5 claude-sonnet-4-6 claude-sonnet-5 deepseek-v4-pro gemini-3-flash-preview gemini-3.1-pro-preview gemini-3.5-flash gemini-3.5-flash-lite gemini-3.7-flash gemini-3.8-flash gemma-4-31b-it glm-5.2 glm-5.3 glm-5.3-flash gpt-oss-120b gpt-oss-20b grok-4.3 grok-4.5 grok-4.6 grok-build-0.1 kimi-k3 minimax-m2.7 minimax-m3 mistral-small-2603 qwen3.6-35b-a3b qwen3.8-2.4t-a95b sonar sonar-reasoning-pro"),
        ("low medium xhigh", "qwen3.8-27b"),
        ("none minimal low medium high xhigh max", "deepseek-v4-flash qwen3.8-max"),
    ]),
    ("api.orcarouter.ai", &[
        ("", "deepseek/deepseek-chat google/gemma-4-26b-a4b-it google/gemma-4-31b-it kimi/kimi-k2.6 kimi/kimi-k2.7-code minimax/minimax-m2.5 minimax/minimax-m2.5-highspeed minimax/minimax-m2.7 minimax/minimax-m2.7-highspeed minimax/minimax-m3 orcarouter/auto qwen/qwen3.5-122b-a10b qwen/qwen3.5-27b qwen/qwen3.5-35b-a3b qwen/qwen3.5-397b-a17b qwen/qwen3.5-flash qwen/qwen3.5-plus qwen/qwen3.6-35b-a3b qwen/qwen3.6-flash qwen/qwen3.6-plus qwen/qwen3.7-flash qwen/qwen3.7-max qwen/qwen3.7-plus xiaomi/mimo-v2.6-flash xiaomi/mimo-v2.6-pro z-ai/glm-4.5 z-ai/glm-4.5-air z-ai/glm-4.6 z-ai/glm-4.7 z-ai/glm-5 z-ai/glm-5.1"),
        ("high max", "deepseek/deepseek-v4-pro deepseek/deepseek-v4-pro-0813"),
        ("low high max", "deepseek/deepseek-v4.1-flash kimi/kimi-k3.1-pro"),
        ("low medium high", "anthropic/claude-fable-5 anthropic/claude-fable-5.1 anthropic/claude-fable-5.2 anthropic/claude-opus-4.6 anthropic/claude-opus-4.7 anthropic/claude-opus-4.8 anthropic/claude-opus-5 anthropic/claude-opus-5.5 anthropic/claude-opus-5.6 anthropic/claude-sonnet-4.6 anthropic/claude-sonnet-5 anthropic/claude-sonnet-5.5 anthropic/claude-sonnet-5.6 grok/grok-4.5"),
        ("none low medium high", "grok/grok-4.3"),
        ("none minimal low medium high max", "thinkingmachines/inkling-2-mini"),
    ]),
    ("api.outerlabs.ai", &[
        ("", "claude-haiku-4-5"),
        ("low medium high xhigh max", "gpt-5.6-luna gpt-5.6-sol gpt-5.6-terra gpt-6-luna gpt-6-sol gpt-6.1-terra"),
    ]),
    ("api.pendra.ai", &[
        ("", "glm-4.7-flash"),
    ]),
    ("api.perplexity.ai", &[
        ("", "perplexity/sonar sonar xai/grok-4.20-reasoning"),
        ("low medium high xhigh", "xai/grok-4.3"),
        ("low medium high xhigh max", "anthropic/claude-opus-4-5 anthropic/claude-opus-4-6 anthropic/claude-sonnet-4-6 google/gemini-3-flash-preview google/gemini-3.1-pro-preview openai/gpt-5-mini openai/gpt-5.1 openai/gpt-5.2 openai/gpt-5.4 openai/gpt-5.5 openai/gpt-5.6-luna openai/gpt-5.6-sol openai/gpt-5.6-terra openai/gpt-6-luna openai/gpt-6-sol openai/gpt-6.1-terra"),
        ("minimal low medium high xhigh max", "perplexity/kimi-k3"),
    ]),
    ("api.pinference.ai", &[
        ("low high xhigh", "qwen/qwen4-35b-a3b"),
        ("low medium xhigh", "qwen/qwen3.8-27b"),
        ("none high xhigh", "deepseek/deepseek-v4-flash deepseek/deepseek-v4-pro z-ai/glm-5.2"),
        ("none low high max", "deepseek/deepseek-v4.1-flash-1017 deepseek/deepseek-v4.1-flash-1214 moonshotai/kimi-k3 moonshotai/kimi-k3.1-pro"),
        ("none low medium high xhigh max", "anthropic/claude-opus-4.8 anthropic/claude-opus-5 anthropic/claude-sonnet-5"),
        ("none medium", "ricursiveai/ripple-65b-preview"),
        ("none minimal low medium high", "google/gemini-3-flash-preview"),
        ("none minimal low medium high max", "thinkingmachines/inkling-2-small"),
    ]),
    ("api.poe.com", &[
        ("", "anthropic/claude-haiku-4.5 anthropic/claude-opus-4.1 anthropic/claude-sonnet-4.5 google/gemini-2.5-flash google/gemini-2.5-flash-lite google/gemini-2.5-pro google/gemini-omni-1.1-flash google/gemma-4-31b novita/deepseek-v3.2 novita/glm-4.6 novita/glm-4.6v novita/glm-4.7 novita/glm-4.7-flash novita/glm-5 novita/kimi-k2.5 novita/kimi-k2.6 novita/minimax-m2.1 openai/gpt-5-pro openai/gpt-5.3-codex-spark"),
        ("low high", "google/gemini-3.1-pro"),
        ("low medium high xhigh", "openai/gpt-5.3-codex"),
        ("medium high", "xai/grok-4.20-multi-agent"),
        ("minimal low high", "google/gemini-3-flash google/gemini-3.1-flash-lite google/gemini-3.5-flash"),
        ("none low medium high xhigh max", "anthropic/claude-opus-4.8"),
    ]),
    ("api.powerspring.eu", &[
        ("low high", "glm-5.3-flash"),
        ("none low high", "deepseek-v4.1-flash"),
        ("none low medium high", "gpt-oss-120b gpt-oss-20b"),
    ]),
    ("api.primalabs.ai", &[
        ("", "primalabs-ai/mimo-v2.6-pro"),
        ("none low high max", "primalabs-ai/deepseek-v4.1-flash-1017 primalabs-ai/kimi-k3.1-pro"),
    ]),
    ("api.privatedeskai.com", &[
        ("none low high max", "deepseek-ai/deepseek-v4-flash-0731"),
    ]),
    ("api.prod.adaptionlabs.ai", &[
        ("", "gemma-4-26b-a4b-it gemma-4-31b-it"),
        ("none high max", "glm-5.2"),
        ("none low high max", "deepseek-v4-flash"),
    ]),
    ("api.qhaigc.net", &[
        ("", "claude-haiku-4-5-20251001 gemini-2.5-flash gemini-3-flash-preview gemini-3-pro-preview gpt-5-mini"),
    ]),
    ("api.qnaigc.com", &[
        ("", "deepseek-v3.1 doubao-seed-2.0-code doubao-seed-2.0-lite doubao-seed-2.0-mini doubao-seed-2.0-pro glm-4.5 minimax/minimax-m2 minimax/minimax-m2.1 minimax/minimax-m2.5 minimax/minimax-m2.5-highspeed moonshotai/kimi-k2.5 qwen3-30b-a3b qwen3-32b qwen3.5-397b-a17b z-ai/glm-4.6 z-ai/glm-4.7 z-ai/glm-5"),
    ]),
    ("api.refuseless.com", &[
        ("low high max", "minimax-m3.1-flash"),
    ]),
    ("api.regolo.ai", &[
        ("", "gemma4-31b qwen3.5-9b qwen3.8-27b"),
    ]),
    ("api.routing.run", &[
        ("", "deepseek-v4-pro kimi-k2.7-code"),
    ]),
    ("api.runcrate.ai", &[
        ("", "deepseek-ai/deepseek-v3.2 moonshotai/kimi-k2.6 openai/gpt-oss-120b qwen/qwen3.8-flash"),
        ("none low high max", "deepseek-ai/deepseek-v4.1-flash-1017"),
    ]),
    ("api.runinfra.ai", &[
        ("", "nvidia/nvidia-nemotron-3.5-lightning-30b-a3b-bf16"),
    ]),
    ("api.sakana.ai", &[
        ("", "sakana-namazu"),
        ("high xhigh", "fugu-max fugu-ultra"),
    ]),
    ("api.sambanova.ai", &[
        ("", "gemma-4-31b-it"),
    ]),
    ("api.sandbase.ai", &[
        ("", "alibaba/qwen3.7-max alibaba/qwen3.7-plus"),
    ]),
    ("api.saygm.com", &[
        ("", "claude-haiku-4-5 qwen3.6-35b-a3b"),
        ("low high max", "deepseek-v4.1-flash kimi-k3.1-pro"),
        ("low medium xhigh", "qwen3.8-27b"),
    ]),
    ("api.scaleway.ai", &[
        ("none low high max", "deepseek-v4-flash-0731 deepseek-v4.1-flash-1017"),
        ("none low medium high", "gemma-4-26b-a4b-it glm-5.2 qwen3.6-35b-a3b"),
    ]),
    ("api.scnet.cn", &[
        ("", "glm-5 glm-5.1 glm-5.2 glm-5.3 glm-5.3-flash kimi-k2.5 kimi-k2.6 kimi-k2.7-code kimi-k3 minimax-m2.5 minimax-m2.7 minimax-m3 qwen3.8-flash qwen3.8-max"),
        ("high max", "deepseek-v4-flash deepseek-v4-flash-0731 deepseek-v4-pro deepseek-v4-pro-0813 deepseek-v4.1-flash"),
    ]),
    ("api.scx.ai", &[
        ("", "kimi-k2.7-code"),
        ("low high max", "deepseek-v4.1-flash"),
        ("low medium high", "minimax-m2.7"),
        ("none low high max", "kimi-k3 kimi-k3.1-pro"),
        ("none low medium xhigh", "qwen3.8-max"),
    ]),
    ("api.siliconflow.cn", &[
        ("", "deepseek-ai/deepseek-r1 deepseek-ai/deepseek-v3.1-terminus deepseek-ai/deepseek-v3.2 moonshotai/kimi-k2.7-code pro/deepseek-ai/deepseek-r1 pro/deepseek-ai/deepseek-v3.1-terminus pro/deepseek-ai/deepseek-v3.2 pro/moonshotai/kimi-k2.6 qwen/qwen3-14b qwen/qwen3-32b qwen/qwen3.5-27b qwen/qwen3.5-35b-a3b qwen/qwen3.5-9b qwen/qwen3.6-27b qwen/qwen3.6-35b-a3b zai-org/glm-4.5-air"),
        ("high max", "deepseek-ai/deepseek-v4-flash deepseek-ai/deepseek-v4-pro deepseek-ai/deepseek-v4.1-flash"),
        ("low medium xhigh", "qwen/qwen3.8-27b"),
    ]),
    ("api.siliconflow.com", &[
        ("", "deepseek-ai/deepseek-r1 deepseek-ai/deepseek-v3.1 deepseek-ai/deepseek-v3.1-terminus deepseek-ai/deepseek-v3.2 deepseek-ai/deepseek-v3.2-exp deepseek-ai/deepseek-v4-flash deepseek-ai/deepseek-v4-flash-0731 deepseek-ai/deepseek-v4-flash-vision-exp deepseek-ai/deepseek-v4-pro deepseek-ai/deepseek-v4-pro-0813 google/gemma-4-26b-a4b-it google/gemma-4-31b-it minimaxai/minimax-m2.5 minimaxai/minimax-m3 moonshotai/kimi-k2.5 moonshotai/kimi-k2.6 moonshotai/kimi-k2.7-code moonshotai/kimi-k3 openai/gpt-oss-120b openai/gpt-oss-20b qwen/qwen3-14b qwen/qwen3-32b qwen/qwen3.5-122b-a10b qwen/qwen3.5-27b qwen/qwen3.5-35b-a3b qwen/qwen3.5-397b-a17b qwen/qwen3.5-9b qwen/qwen3.6-27b qwen/qwen3.6-35b-a3b qwen/qwen3.8-2.4t-a95b stepfun-ai/step-3.5-flash tencent/hy3 zai-org/glm-4.5-air zai-org/glm-5 zai-org/glm-5.1 zai-org/glm-5v-turbo"),
    ]),
    ("api.sparrowcodes.com", &[
        ("", "qwen/qwen3.7-flash qwen/qwen3.7-plus xiaomi/mimo-v2.6-flash z-ai/glm-4.7-flash"),
        ("low high", "deepseek/deepseek-v4.1-flash z-ai/glm-5.3-flash"),
        ("low medium high", "anthropic/claude-fable-5.1 anthropic/claude-haiku-5.5 anthropic/claude-opus-5.5 anthropic/claude-sonnet-5.5 openai/gpt-6-astra openai/gpt-6-luna openai/gpt-6.1-sol openai/gpt-6.1-terra"),
    ]),
    ("api.stdcmpt.com", &[
        ("", "minimax/minimax-m3 qwen/qwen3.7-flash qwen/qwen3.7-max qwen/qwen3.7-plus xiaomi/mimo-v2.6-flash xiaomi/mimo-v2.6-pro"),
        ("minimal low medium high xhigh", "qwen/qwen3.8-max-0902"),
        ("none high xhigh", "deepseek/deepseek-v4-flash deepseek/deepseek-v4-pro z-ai/glm-5.2"),
        ("none low high max", "deepseek/deepseek-v4-flash-0731 deepseek/deepseek-v4-pro-0813 moonshotai/kimi-k3"),
        ("none low medium high", "x-ai/grok-4.3"),
        ("none low medium high xhigh max", "anthropic/claude-haiku-5.5 anthropic/claude-opus-5 anthropic/claude-sonnet-5"),
    ]),
    ("api.steadyrouter.com", &[
        ("", "kimi-k2.6 minimax-m3"),
        ("low high max", "deepseek-v4.1-flash kimi-k3.1-pro"),
    ]),
    ("api.synthetic.new", &[
        ("low high max", "hf:moonshotai/kimi-k3.1-pro"),
        ("low medium xhigh", "hf:qwen/qwen3.8-27b hf:thinkingmachines/inkling-2-mini"),
        ("none low high xhigh max", "hf:deepseek-ai/deepseek-v4.1-flash-1214"),
        ("none low medium high", "hf:openai/gpt-oss-120b"),
    ]),
    ("api.teamorouter.com", &[
        ("low high max", "kimi-k3.1-pro"),
    ]),
    ("api.teapotrouter.com", &[
        ("", "claude-haiku-4-5"),
    ]),
    ("api.tensorx.ai", &[
        ("", "minimax/minimax-m3 moonshotai/kimi-k2.5 moonshotai/kimi-k2.6 moonshotai/kimi-k2.7-code moonshotai/kimi-k3 z-ai/glm-5-turbo z-ai/glm-5.1"),
        ("high max", "deepseek/deepseek-v4-flash-0731 deepseek/deepseek-v4-pro deepseek/deepseek-v4-pro-0813"),
        ("low medium xhigh", "qwen/qwen3.8-27b"),
        ("minimal low medium high xhigh max", "deepseek/deepseek-r1-0528 minimax/minimax-m2.5"),
        ("none low high max", "deepseek/deepseek-v4.1-flash-1017 deepseek/deepseek-v4.1-flash-1214"),
        ("none minimal low medium high xhigh max", "deepseek/deepseek-v3.2 qwen/qwen3.5-9b z-ai/glm-5v-turbo"),
    ]),
    ("api.thegrid.ai", &[
        ("low medium high xhigh max", "claude-opus-latest"),
    ]),
    ("api.therouter.ai", &[
        ("", "anthropic/claude-haiku-4.5"),
    ]),
    ("api.together.xyz", &[
        ("", "nvidia/nvidia-nemotron-3.5-super-vl qwen/qwen3.5-9b ricursive-ai/ripple-65b-preview"),
        ("minimal low medium high max", "thinkingmachines/inkling-2-small"),
        ("none low high max", "deepseek-ai/deepseek-v4.1-flash-1017 deepseek-ai/deepseek-v4.1-flash-1214 moonshotai/kimi-k3"),
        ("none low medium high max", "moonshotai/kimi-k3.1-pro"),
        ("none low medium high xhigh", "meta-models/muse-spark-open-816b-a42b"),
    ]),
    ("api.tokenfactory.nebius.com", &[
        ("", "minimaxai/minimax-m3 nvidia/nemotron-3-super-120b-a12b"),
        ("low medium high", "zai-org/glm-5.2"),
        ("minimal low medium high xhigh max", "reflection/beam"),
        ("none high", "nvidia/nemotron-3-ultra-550b-a55b"),
        ("none low high max", "deepseek-ai/deepseek-v4-pro-0813 deepseek-ai/deepseek-v4.1-flash-1017"),
        ("none low medium high max", "moonshotai/kimi-k3 moonshotai/kimi-k3.1-pro"),
        ("none low medium high xhigh max", "minimaxai/minimax-m3.1-flash"),
    ]),
    ("api.tokengo.com", &[
        ("", "deepseek/deepseek-v3.1 deepseek/deepseek-v3.2 minimax/minimax-m2.5 moonshotai/kimi-k2.6 qwen/qwen3.5-397b-a17b z-ai/glm-5 z-ai/glm-5.1"),
        ("high max", "deepseek/deepseek-v4-pro"),
    ]),
    ("api.tokenify.dev", &[
        ("low high max", "deepseek/deepseek-v4.1-flash"),
    ]),
    ("api.tokenlab.amd.com", &[
        ("", "gemma-4-31b-it"),
        ("none minimal low medium high xhigh max", "deepseek-v4-flash deepseek-v4.1-flash"),
    ]),
    ("api.trustedrouter.com", &[
        ("", "aion-labs/aion-2.0 aion-labs/aion-3.0 aion-labs/aion-3.0-mini anthropic/claude-haiku-4.5 anthropic/claude-opus-4.5 deepseek/deepseek-r1-0528 deepseek/deepseek-v3.1 deepseek/deepseek-v3.1-terminus deepseek/deepseek-v3.2 deepseek/deepseek-v3.2-exp deepseek/deepseek-v4-flash-0731-fast deepseek/deepseek-v4-pro-0423 deepseek/deepseek-v4.1-flash-1017-fast elorian/glimpse google/gemini-2.5-flash google/gemini-2.5-flash-lite google/gemini-2.5-pro google/gemma-4-26b-a4b-it google/gemma-4-31b-it inclusionai/ling-3.1-flash inclusionai/ling-3.2-flash inclusionai/lingsante-3.1-air-vl minimax/minimax-m2 minimax/minimax-m2.5 minimax/minimax-m2.7 minimax/minimax-m3 moonshotai/kimi-k2.5 moonshotai/kimi-k2.6 moonshotai/kimi-k2.7-code moonshotai/kimi-k2.7-code-highspeed moonshotai/kimi-k3-fast nvidia/nemotron-3.5-lightning nvidia/nemotron-3.5-super-vl nvidia/nemotron-3.5-super-vl-120b-a12b openai/gpt-oss-safeguard-120b qwen/qwen-flash qwen/qwen3-14b qwen/qwen3-30b-a3b qwen/qwen3-32b qwen/qwen3.5-122b-a10b qwen/qwen3.5-27b qwen/qwen3.5-2b qwen/qwen3.5-35b-a3b qwen/qwen3.5-397b-a17b qwen/qwen3.5-9b qwen/qwen3.5-flash qwen/qwen3.5-plus qwen/qwen3.6-27b qwen/qwen3.6-35b-a3b qwen/qwen3.6-plus qwen/qwen3.7-max qwen/qwen3.7-plus qwen/qwen3.8-flash stepfun/step-3.5-flash stepfun/step-3.5-flash-2603 tencent/hy4-flash tngtech/deepseek-r1t2-chimera xiaomi/mimo-v2.6-flash xiaomi/mimo-v2.6-pro xiaomi/mimo-v2.6-pro-ultraspeed z-ai/glm-4.5-air z-ai/glm-4.6 z-ai/glm-4.7 z-ai/glm-4.7-flash z-ai/glm-5 z-ai/glm-5.1 z-ai/glm-5.3-fast z-ai/glm-5v-turbo zai-org/glm-4.5-air zai-org/glm-4.6 zai-org/glm-4.7 zai-org/glm-5"),
        ("low medium high", "x-ai/grok-4.5"),
        ("minimal low medium high max", "thinkingmachines/inkling-2-small"),
        ("none high xhigh", "deepseek/deepseek-v4-flash deepseek/deepseek-v4-pro z-ai/glm-5.2"),
        ("none low high", "tencent/hy4"),
        ("none low high max", "deepseek/deepseek-v4-flash-0731 deepseek/deepseek-v4-flash-vision-exp deepseek/deepseek-v4-pro-0813 deepseek/deepseek-v4.1-flash-1017 deepseek/deepseek-v4.1-flash-1214 moonshotai/kimi-k3.1-pro"),
        ("none low medium high", "anthropic/claude-haiku-5.5 inception/mercury-3 trustedrouter/auto x-ai/grok-4.3"),
        ("none low medium high xhigh max", "anthropic/claude-opus-4.8 anthropic/claude-opus-5 anthropic/claude-sonnet-5"),
        ("none low medium xhigh", "qwen/qwen3.8-max"),
        ("none minimal low medium high", "google/gemini-3-flash-preview"),
        ("none minimal low medium high max", "thinkingmachines/inkling-2-mini"),
        ("none minimal low medium high xhigh", "qwen/qwen3.6-flash qwen/qwen3.7-flash"),
    ]),
    ("api.trustedtokens.eu", &[
        ("", "auto"),
        ("none low high max", "deepseek-ai/deepseek-v4.1-flash-1017 deepseek-ai/deepseek-v4.1-flash-1214"),
        ("none medium", "google/gemma-4-26b-a4b-it qwen/qwen3.6-35b-a3b-fp8"),
    ]),
    ("api.unorouter.com", &[
        ("", "claude-haiku-4-5-20251001 claude-sonnet-5 deepseek-v4-flash deepseek-v4-flash:free deepseek-v4-pro gemini-3.5-flash glm-5.2 gpt-5.5 kimi-k2.6 minimax-m2.7 nemotron-3-ultra-550b-a55b:free"),
    ]),
    ("api.unrestricted.sh", &[
        ("none low high max", "deepseek-v4.1-flash-1017 deepseek-v4.1-flash-uncensored"),
        ("none low medium xhigh", "qwen3.8-27b-uncensored"),
    ]),
    ("api.vivgrid.com", &[
        ("", "kimi-k3"),
        ("high max", "deepseek-v4-pro-0813"),
        ("low high max", "deepseek-v4.1-flash"),
        ("none low medium high", "deepseek-v4-pro"),
    ]),
    ("api.vultrinference.com", &[
        ("", "mimo-v2.6-flash-rl mimo-v2.6-pro-rl nemotron-3-nano-omni-30b-a3b-reasoning"),
        ("low high max", "deepseek-v4.1-flash"),
        ("low medium xhigh", "qwen3.8-27b"),
    ]),
    ("api.wallabytoken.com", &[
        ("low high max", "moonshotai/kimi-k3.1-pro"),
        ("low medium high max", "moonshotai/kimi-k3"),
    ]),
    ("api.watt-cloud.com", &[
        ("", "deepseek-v4-flash deepseek-v4-flash-0731 deepseek-v4-pro deepseek-v4.1-flash deepseek-v4.1-flash-1017 glm-5.1 glm-5.2 kimi-k2.5 kimi-k2.7-code kimi-k3 minimax-m3 qwen3.5-122b-a10b qwen3.5-27b qwen3.5-35b-a3b qwen3.5-397b-a17b"),
    ]),
    ("api.xiaomimimo.com", &[
        ("", "mimo-v2.6-flash mimo-v2.6-pro mimo-v2.6-pro-ultraspeed"),
    ]),
    ("api.z.ai", &[
        ("", "glm-4.5 glm-4.5-air glm-4.5v glm-4.6 glm-4.6v glm-4.7 glm-4.7-flash glm-4.7-flashx glm-5 glm-5-turbo glm-5.1 glm-5v-turbo"),
    ]),
    ("api.zerogpu.ai", &[
        ("", "gpt-oss-120b qwen3.6-35b-a3b"),
        ("low high max", "deepseek-v4.1-flash"),
    ]),
    ("app.frogbot.ai", &[
        ("", "claude-haiku-4-5 deepseek-v4-pro gemini-2.5-flash gemini-2.5-pro grok-4-1-fast-reasoning kimi-k2-6"),
        ("low medium high", "claude-opus-4-6 claude-opus-4-7 claude-sonnet-4-6 gemini-3-flash-preview gpt-5-4-mini gpt-5-5 grok-4-3"),
        ("low medium high max", "kimi-k3"),
        ("low medium high xhigh", "grok-4-5"),
    ]),
    ("ark.ap-southeast.bytepluses.com", &[
        ("none minimal low medium high xhigh max", "seed-2-0-code-preview-260328 seed-2-0-lite-260428 seed-2-0-mini-260428 seed-2-0-pro-260328"),
    ]),
    ("ark.cn-beijing.volces.com", &[
        ("", "deepseek-v4-flash deepseek-v4-pro"),
        ("low high max", "deepseek-v4.1-flash kimi-k3.1-pro"),
        ("none high max", "glm-5-2-260617"),
        ("none low high", "doubao-seed-2.0-mini"),
        ("none low high max", "deepseek-v4-1-flash-260910 deepseek-v4-1-flash-261017 deepseek-v4-1-flash-economy-261017 deepseek-v4-flash-ga-260731 deepseek-v4-pro-ga-260813"),
        ("none low medium high", "doubao-seed-2-0-lite-260428 doubao-seed-2-0-mini-260428"),
    ]),
    ("cc.freemodel.dev", &[
        ("", "claude-haiku-4-5-20251001"),
    ]),
    ("chat.d.run", &[
        ("", "public/deepseek-r1"),
    ]),
    ("cheapllm.shop", &[
        ("none low high max", "deepseek-v4.1-flash-1017 deepseek-v4.1-flash-1214"),
    ]),
    ("cloud-api.near.ai", &[
        ("", "anthropic/claude-fable-5 anthropic/claude-fable-5-1 anthropic/claude-fable-5-2 anthropic/claude-haiku-4-5 anthropic/claude-opus-4-6 anthropic/claude-opus-4-7 anthropic/claude-opus-4-8 anthropic/claude-opus-5 anthropic/claude-sonnet-4-6 anthropic/claude-sonnet-5 google/gemini-2.5-flash-lite google/gemini-3.1-flash-lite google/gemini-3.5-flash-lite google/gemini-3.8-flash google/gemini-4-carbon google/gemini-4-hydrogen google/gemini-4-neon google/gemini-helium qwen/qwen3.6-35b-a3b-fp8 qwen/qwen3.8-27b"),
        ("low high max", "deepseek-ai/deepseek-v4.1-flash-1214-abliterated moonshotai/kimi-k3.1-pro"),
    ]),
    ("coding-intl.dashscope.aliyuncs.com", &[
        ("", "glm-5 kimi-k2.5 minimax-m2.5 qwen3.5-plus qwen3.6-plus qwen3.7-plus"),
    ]),
    ("coding-plan-endpoint.kuaecloud.net", &[
        ("", "glm-4.7"),
    ]),
    ("coding.dashscope.aliyuncs.com", &[
        ("", "glm-5 kimi-k2.5 minimax-m2.5 qwen3.5-plus qwen3.6-plus qwen3.7-plus"),
    ]),
    ("console.tenstorrent.com", &[
        ("none low medium high xhigh max", "minimaxai/minimax-m3.1-flash"),
    ]),
    ("daoxe.com", &[
        ("low medium high", "claude-haiku-4-5-20251001 claude-opus-4-8 claude-sonnet-4-6 gpt-5.4 gpt-5.5 grok-4.3 grok-4.5 kimi-k2.5"),
    ]),
    ("dashscope-intl.aliyuncs.com", &[
        ("", "kimi/kimi-k3 qwen-flash qwen3.5-122b-a10b qwen3.5-27b qwen3.5-35b-a3b qwen3.5-397b-a17b qwen3.5-flash qwen3.5-plus qwen3.6-27b qwen3.6-35b-a3b qwen3.6-flash qwen3.6-plus qwen3.7-flash qwen3.7-max qwen3.7-plus"),
    ]),
    ("dashscope.aliyuncs.com", &[
        ("", "antdigital/ling-3.1-flash antdigital/ling-3.2-air glm-5 glm-5.1 kimi-k2.5 kimi-k2.6 kimi/kimi-k3 kimi/kimi-k3.1-pro kimi/kimi-k3.1-pro-highspeed minimax-m2.5 minimax/minimax-m2.1 minimax/minimax-m2.7 minimax/minimax-m3 qwen-flash qwen3.5-122b-a10b qwen3.5-27b qwen3.5-35b-a3b qwen3.5-397b-a17b qwen3.5-flash qwen3.5-plus qwen3.6-27b qwen3.6-35b-a3b qwen3.6-flash qwen3.6-plus qwen3.7-flash qwen3.7-max qwen3.7-plus siliconflow/deepseek-r1-0528 siliconflow/deepseek-v3.1-terminus siliconflow/deepseek-v3.2 xiaomi/mimo-v2.6-pro-ultraspeed"),
        ("high max", "deepseek-v4-pro vanchin/deepseek-v4-pro"),
        ("low high max", "deepseek-v4.1-flash vanchin/deepseek-v4.1-flash"),
        ("low medium high", "stepfun/step-5"),
    ]),
    ("developer.amd.com.cn", &[
        ("", "gemma-4-31b-it mimo-v2.6-flash"),
        ("low medium", "qwen3.8-27b"),
        ("none minimal low medium high xhigh max", "deepseek-v4-flash deepseek-v4-flash-vision-exp deepseek-v4.1-flash qwen4-35b-a3b"),
    ]),
    ("gate.joingonka.ai", &[
        ("", "minimaxai/minimax-m2.7"),
        ("none low high max", "deepseek-ai/deepseek-v4-flash-0731"),
        ("none max", "zai-org/glm-5.3-flash"),
    ]),
    ("gateway.dothoosh.com", &[
        ("", "kimi-k2.6 kimi-k2.7-code"),
        ("low high max", "kimi-k3.1-pro"),
    ]),
    ("gateway.inference.coop", &[
        ("", "regolo/gemma4-31b"),
        ("none minimal low medium high", "greenpt/glm-5.3 greenpt/glm-5.3-flash greenpt/kimi-k3.1-pro"),
        ("none minimal low medium high xhigh max", "greenpt/deepseek-v4.1-flash tinfoil/deepseek-v4-1-flash"),
    ]),
    ("gateway.respan.ai", &[
        ("low high max", "kimi-k3.1-pro"),
        ("none high max", "glm-5.2"),
        ("none low high max", "deepseek-v4-pro"),
    ]),
    ("generativelanguage.googleapis.com", &[
        ("", "gemini-2.5-flash gemini-2.5-flash-lite gemini-2.5-pro gemma-4-26b-a4b-it gemma-4-31b-it"),
    ]),
    ("gisoo.pro", &[
        ("low high", "alibaba/glm-5.3 deepseek-v4-pro"),
        ("low medium high", "claude-fable-5-1 claude-haiku-5-5 claude-opus-5-5 claude-sonnet-5-5 gpt-5.6-luna gpt-5.6-sol gpt-5.6-terra gpt-6-astra"),
    ]),
    ("github-copilot", &[
        ("", "claude-haiku-4.5"),
        ("low high max", "kimi-k3.1-pro"),
        ("low medium high", "grok-4.5"),
        ("low medium high max", "claude-sonnet-4.6"),
        ("low medium high xhigh", "gpt-5.3-codex"),
    ]),
    ("go.fastrouter.ai", &[
        ("", "anthropic/claude-opus-4.1 anthropic/claude-sonnet-4.6 google/gemini-2.5-flash google/gemini-2.5-pro google/gemini-3-pro-image-preview google/gemma-4-31b-it minimax/minimax-m2.7 minimax/minimax-m2.7-highspeed moonshotai/kimi-k2.6 openai/gpt-5 sarvam/sarvam-105b z-ai/glm-5 z-ai/glm-5.1"),
        ("low high max", "moonshotai/kimi-k3.1-pro"),
        ("low medium high", "anthropic/claude-haiku-5.5 anthropic/claude-sonnet-5.5 google/gemini-3.1-flash-image-preview google/gemini-3.5-flash openai/gpt-5-mini openai/gpt-5-nano openai/gpt-5.3-codex openai/gpt-5.4-mini openai/gpt-5.4-nano openai/gpt-5.5 openai/gpt-5.5-pro x-ai/grok-4.3 x-ai/grok-4.5"),
        ("low medium high xhigh max", "anthropic/claude-opus-4.7"),
    ]),
    ("hyper.charm.land", &[
        ("low high max", "kimi-k3.1-pro"),
        ("low medium high", "gemma-4-26b-a4b-it"),
        ("minimal low medium high", "qwen3.8-2.4t-a95b"),
        ("none minimal low medium high", "qwen3.8-27b qwen3.8-flash qwen3.8-max"),
        ("none minimal low medium high xhigh max", "gpt-oss-120b"),
    ]),
    ("inference.baseten.co", &[
        ("", "nvidia/nvidia-nemotron-3.5-super-vl-120b-a12b"),
        ("minimal low medium high xhigh max", "reflection/beam-1.0"),
        ("none high", "nvidia/nvidia-nemotron-3-ultra-550b-a55b"),
        ("none high max", "deepseek-ai/deepseek-v4.1-flash deepseek-ai/deepseek-v4.1-flash-fast zai-org/glm-5.2"),
        ("none low high max", "deepseek-ai/deepseek-v4-flash-0731 deepseek-ai/deepseek-v4-pro-0813 deepseek-ai/deepseek-v4.1-flash-1017 deepseek-ai/deepseek-v4.1-flash-1214 moonshotai/kimi-k3 zai-org/glm-5.2-fast"),
        ("none low medium high max", "moonshotai/kimi-k3.1-pro"),
        ("none minimal low medium high xhigh max", "openai/gpt-oss-120b"),
    ]),
    ("inference.do-ai.run", &[
        ("", "gemma-4-31b-it"),
        ("low high max", "kimi-k3.1-pro"),
        ("low medium high", "minimax-m2.5"),
        ("medium high xhigh", "glm-5.2"),
        ("none low high", "nemotron-3.5-super-vl"),
        ("none low high max", "deepseek-v4-flash-0731 deepseek-v4-pro deepseek-v4-pro-0813 deepseek-v4.1-flash-1017"),
        ("none low medium high", "kimi-k2.6"),
        ("none low medium high max", "nemotron-nano-12b-v2-vl"),
    ]),
    ("inference.generativeai.us-chicago-1.oci.oraclecloud.com", &[
        ("none low medium high xhigh", "xai.grok-4.3"),
    ]),
    ("inference.phala.com", &[
        ("", "deepseek/deepseek-v3.2 google/gemma-4-31b-it moonshotai/kimi-k2.6 qwen/qwen3.5-27b qwen/qwen3.5-397b-a17b qwen/qwen3.6-27b qwen/qwen3.6-35b-a3b z-ai/glm-5.1"),
        ("low high max", "moonshotai/kimi-k3.1-pro phala/deepseek-v4.1-flash-1017-uncensored phala/deepseek-v4.1-flash-1214-uncensored"),
        ("low high xhigh", "phala/qwen4-35b-a3b-uncensored qwen/qwen4-35b-a3b"),
        ("low medium xhigh", "qwen/qwen3.8-27b"),
    ]),
    ("inference.poolside.ai", &[
        ("", "poolside/laguna-xs-2.1"),
    ]),
    ("inference.runanywhere.ai", &[
        ("", "minimax-m3"),
        ("none low high max", "deepseek-v4-flash-0731 deepseek-v4.1-flash-1017 kimi-k3"),
    ]),
    ("inference.tinfoil.sh", &[
        ("none low high xhigh max", "deepseek-v4-1-flash deepseek-v4-1-flash-1214"),
    ]),
    ("inference.us-west.modal.direct", &[
        ("", "moonshotai/kimi-k3"),
        ("low high max", "deepseek-ai/deepseek-v4.1-flash moonshotai/kimi-k3.1-pro"),
    ]),
    ("inference.verda.com", &[
        ("low medium high max", "glm-5-4"),
    ]),
    ("integrate.api.nvidia.com", &[
        ("", "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning nvidia/nemotron-3.5-lightning-30b-a3b poolside/laguna-xs-2.1 qwen/qwen4-35b-a3b"),
        ("low high max", "moonshotai/kimi-k3.1-pro"),
        ("none minimal low medium high xhigh max", "stepfun-ai/step-5-preview"),
    ]),
    ("jzstoken.com", &[
        ("", "claude-haiku-4-5-20251001 kimi-k2.6"),
        ("low high max", "kimi-k3.1-pro"),
        ("none low medium high xhigh max", "claude-opus-4-7 claude-opus-4-8 claude-opus-5 claude-sonnet-5"),
    ]),
    ("kenari.id", &[
        ("low medium high", "hy4-flash"),
        ("none low high", "hy4"),
        ("none low high max", "deepseek-v4-flash-0731"),
        ("none low medium high", "minimax-m3 nemotron-3-nano-omni-30b-a3b-reasoning:free"),
        ("none low medium high xhigh", "qwen4-35b-a3b-uncensored"),
    ]),
    ("korouter.ai", &[
        ("", "claude-haiku-4-5"),
        ("low high max", "deepseek-v4.1-flash"),
    ]),
    ("llm.chutes.ai", &[
        ("", "moonshotai/kimi-k2.7-code qwen/qwen3.8-2.4t-a95b qwen/qwen3.8-max-0902 qwen/qwen4-max zai-org/glm-5.2-fast zai-org/glm-5.3"),
    ]),
    ("llm.kimchi.dev", &[
        ("", "gemma-4-31b minimax-m3"),
        ("low high max", "kimi-k3.1-pro"),
        ("none low high max", "deepseek-v4-flash-0731 deepseek-v4.1-flash-1017 deepseek-v4.1-flash-1214"),
    ]),
    ("llm.scalefrequency.com", &[
        ("", "google/gemma-4-26b-a4b-it"),
    ]),
    ("llm.stoney-cloud.com", &[
        ("", "google/gemma-4-31b-it minimaxai/minimax-m2.5"),
        ("low medium xhigh", "qwen/qwen3.8-27b"),
        ("none low medium", "nvidia/nvidia-nemotron-3-super-120b-a12b"),
    ]),
    ("llm.submodel.ai", &[
        ("", "deepseek-ai/deepseek-r1-0528 deepseek-ai/deepseek-v3.1 openai/gpt-oss-120b zai-org/glm-4.5-air"),
    ]),
    ("llmtr.com", &[
        ("", "perplexity/sonar-deep-research qwen/qwen-flash qwen/qwen3.5-397b-a17b qwen/qwen3.5-plus qwen/qwen3.6-flash qwen/qwen3.6-plus qwen/qwen3.7-plus"),
        ("high xhigh", "sakana/fugu-ultra"),
        ("none minimal low medium high xhigh", "thinkingmachines/inkling thinkingmachines/inkling-small"),
    ]),
    ("maas-api.ebcloud.com", &[
        ("", "deepseek-v4-flash deepseek-v4-pro glm-5.1 kimi-k2.6"),
    ]),
    ("moark.com", &[
        ("", "deepseek-v4-flash deepseek-v4-flash-0731 deepseek-v4-pro glm-5.3 kimi-k2.6 kimi-k3 minimax-m2.7 qwen3.6-flash"),
    ]),
    ("model.graphn.ai", &[
        ("low high max", "deepseek-v4.1-flash"),
        ("low medium xhigh", "qwen3.8-27b"),
    ]),
    ("model.inferx.net", &[
        ("", "deepseek-v4-flash qwen3.6-35b-a3b-fp8"),
    ]),
    ("modelishub.com", &[
        ("", "qwen/qwen3.7-max qwen/qwen3.7-plus"),
        ("low medium high max", "gemini-2.5-pro"),
        ("minimal low medium high max", "gemini-2.5-flash"),
        ("none high max", "deepseek-v4-flash deepseek-v4-pro"),
    ]),
    ("models.mixlayer.ai", &[
        ("", "qwen/qwen3.5-122b-a10b qwen/qwen3.5-27b qwen/qwen3.5-35b-a3b qwen/qwen3.5-397b-a17b qwen/qwen3.5-9b"),
    ]),
    ("models.think.evroc.com", &[
        ("", "google/gemma-4-26b-a4b-it moonshotai/kimi-k2.6 qwen/qwen3.6-35b-a3b"),
        ("low medium xhigh", "qwen/qwen3.8-27b"),
    ]),
    ("nano-gpt.com", &[
        ("", "aion-labs/aion-2.0 aion-labs/aion-3.0 aion-labs/aion-3.0-mini aion-labs/aion-3.5 aion-labs/aion-3.5-mini amazon/nova-2-lite-v1 anthropic/claude-haiku-4.5 anthropic/claude-sonnet-5 arnict/deepseek-v4.1-flash-1214-uncensored arnict/deepseek-v4.1-flash-1214-uncensored:thinking bytedance-seed/seed-2-1-turbo bytedance-seed/seed-2.0-lite creekside/qwen4-35b-a3b-uncensored deepseek-ai/deepseek-r1-0528 deepseek-ai/deepseek-v3.1 deepseek-ai/deepseek-v3.2-exp deepseek-chat deepseek/deepseek-v3.2 deepseek/deepseek-v4.1-flash-1214-abliterated doubao-seed-2-0-pro-260215 elorian/glimpse gemini-3-pro-image-preview google/gemini-nano-banana-3 google/gemma-4-26b-a4b-it google/gemma-4-31b-it inclusionai/ling-3.0-flash inclusionai/lingsante-3.1-air-vl liquid/lfm-2.5-24b-a2b meituan/longcat-2.5 mercury-2 minimax/minimax-m2.1 minimax/minimax-m2.5 minimax/minimax-m2.7 minimax/minimax-m3 moonshotai/kimi-k2.5 moonshotai/kimi-k2.6 moonshotai/kimi-k2.7-code moonshotai/kimi-k2.7-code-highspeed nvidia/nemotron-3-super-120b-a12b nvidia/nemotron-3-ultra-550b-a55b perceptron/perceptron-mk1 prism-ml/ternary-bonsai-2-9b qwen/qwen3-14b qwen/qwen3-30b-a3b qwen/qwen3-32b qwen/qwen3.5-122b-a10b qwen/qwen3.5-27b qwen/qwen3.5-35b-a3b qwen/qwen3.5-397b-a17b qwen/qwen3.5-9b qwen/qwen3.5-flash qwen/qwen3.5-plus qwen/qwen3.6-27b qwen/qwen3.6-35b-a3b qwen/qwen3.6-flash qwen/qwen3.6-plus qwen/qwen3.8-27b qwen/qwen3.8-27b-uncensored qwen/qwen3.8-max reka/reka-flash-3 tee/ergo-1.0 tee/gemma-4-31b-it tee/gemma4-31b tee/gpt-oss-120b tee/qwen3.6-27b tee/qwen3.6-35b-a3b tee/qwen3.8-27b thinkingmachines/inkling thinkingmachines/inkling-small upstage/solar-mini-4-5 upstage/solar-pro-4-contributor upstage/solar-pro4 z-ai/glm-4.5-air z-ai/glm-4.6v z-ai/glm-4.7 z-ai/glm-4.7-flash z-ai/glm-5 z-ai/glm-5v-turbo"),
        ("high max", "z-ai/glm-latest"),
        ("low high max", "deepseek/deepseek-v4.1-flash-abliterated moonshotai/kimi-k3.1-pro tee/kimi-k3.1-pro"),
        ("low medium high", "anthropic/claude-sonnet-5.5 x-ai/grok-4.3 x-ai/grok-4.5"),
        ("low medium high max", "anthropic/claude-opus-5.6"),
        ("low medium high xhigh", "google/gemini-flash-latest openai/gpt-5.3-codex"),
        ("low medium high xhigh max", "anthropic/claude-opus-4.5 anthropic/claude-opus-4.6 anthropic/claude-opus-4.7 anthropic/claude-sonnet-4.5 anthropic/claude-sonnet-4.6 astorias/kimi-k3.1-pro-uncensored minimax/minimax-latest openai/gpt-chat-latest openai/gpt-sol-latest tee/glm-5.2:thinking"),
        ("minimal low medium high", "google/gemini-3.7-flash google/gemini-3.8-flash"),
        ("minimal low medium high xhigh", "meta/muse-glimmer-30b meta/muse-spark-1.3"),
        ("minimal low medium high xhigh max", "thinkingmachines/inkling-2-small"),
        ("none high", "dealignai/deepseek-v4.1-flash-1214-uncensored deepseek/deepseek-v4.1-flash-1017-abliterated heabsy/deepseek-v4.1-flash-1214-uncensored mistralai/mistral-large-4 qwen/qwen3.7-flash qwen/qwen3.7-max qwen/qwen3.7-plus qwen/qwen3.8-flash qwen/qwen3.8-omni-flash xiaomi/mimo-v2.6-flash z-ai/glm-5.1"),
        ("none high max", "deepseek/deepseek-v4-flash tee/glm-5.2 z-ai/glm-5.2"),
        ("none low high", "tencent/hy4"),
        ("none low high max", "deepseek/deepseek-v4-flash-0731 deepseek/deepseek-v4-flash-latest deepseek/deepseek-v4-flash-vision-exp deepseek/deepseek-v4-pro-0813 deepseek/deepseek-v4.1-flash-1017 deepseek/deepseek-v4.1-flash-1214 tee/deepseek-v4.1-flash-1214"),
        ("none low high xhigh", "tee/qwen4-35b-a3b-uncensored"),
        ("none low high xhigh max", "lyber/deepseek-v4.1-flash-1214-abliterated"),
        ("none low medium high", "deepseek/deepseek-v4.1-flash-uncensored inclusionai/ling-3.0-flash-vl inclusionai/ling-3.2-air qwen/qwen4-35b-a3b radixark/daisyrose-27b"),
        ("none low medium high max", "dealignai/qwen4-35b-a3b-abliterated qwen/qwen3.8-max-0902 tee/deepseek-v4.1-flash"),
        ("none low medium high xhigh max", "openuncensored/deepseek-v4.1-flash-1214-uncensored openuncensored/deepseek-v4.1-flash-1214-uncensored:thinking"),
        ("none medium high", "nvidia/nemotron-3.5-super-vl"),
        ("none minimal low medium high xhigh", "openai/gpt-5.1-codex-max"),
        ("none minimal low medium high xhigh max", "abliteration-ai/abliterated-model-large abliteration-ai/abliterated-model-large-flash abliteration-ai/abliterated-model-large-flash-v2 deepseek/deepseek-v4.1-flash-1214-uncensored deepseek/deepseek-v4.1-flash-1214-uncensored:thinking particle-ai/particle-1 thinkingmachines/inkling-2-mini"),
    ]),
    ("nokeep.ai", &[
        ("low high", "glm-5.3-flash-uncensored"),
        ("none low high max", "deepseek-v4.1-flash-uncensored"),
    ]),
    ("oai.endpoints.kepler.ai.cloud.ovh.net", &[
        ("none low high max", "deepseek-v4.1-flash-1017"),
        ("none low medium high", "qwen3.5-9b"),
        ("none minimal low medium high", "qwen3.6-27b qwen3.6-35b-a3b qwen3.8-27b"),
    ]),
    ("ollama.com", &[
        ("", "kimi-k2.6 kimi-k2.7-code mimo-v2.6-flash mimo-v2.6-pro minimax-m2.7"),
        ("low high max", "deepseek-v4.1-flash"),
        ("low medium high max", "ergo inkling-2-small minimax-m3 muse-spark-open"),
        ("none high", "mistral-large-4"),
    ]),
    ("open.bigmodel.cn", &[
        ("", "glm-4.5 glm-4.5-air glm-4.5v glm-4.6 glm-4.6v glm-4.7 glm-4.7-flash glm-4.7-flashx glm-5 glm-5.1 glm-5v-turbo"),
    ]),
    ("openai.blueclaw.network", &[
        ("low medium xhigh", "qwen3.8-27b"),
    ]),
    ("openai.bothub.ru", &[
        ("none high max", "deepseek-v4-pro-0813"),
        ("none low high max", "deepseek-v4-flash-0731"),
    ]),
    ("opencode.ai", &[
        ("", "claude-haiku-4-5 claude-sonnet-4-5 glm-4.6 glm-4.7 glm-5 glm-5.1 grok-build-0.1 kimi-k2.5 kimi-k2.6 longcat-2.5 mimo-v2.5 mimo-v2.5-pro mimo-v2.6-flash mimo-v2.6-pro minimax-m2.1 minimax-m2.5 minimax-m2.7 minimax-m3 nemotron-3.5-lightning-free nemotron-3.5-super-vl qwen3.5-plus qwen3.6-plus qwen3.7-plus"),
        ("high max", "deepseek-v4-pro"),
        ("low high max", "deepseek-v4.1-flash deepseek-v4.1-flash-fast kimi-k3.1-pro"),
        ("low high xhigh", "qwen4-max"),
        ("low medium high", "grok-4.5"),
        ("minimal low medium high xhigh", "muse-spark-1.3"),
        ("none high", "mistral-large-4"),
    ]),
    ("paraloncloud.com", &[
        ("", "qwen3.8-27b"),
    ]),
    ("pass.wafer.ai", &[
        ("", "ergo"),
        ("none high max", "kimi-k3 kimi-k3.1-pro"),
        ("none low high max", "deepseek-v4-pro deepseek-v4.1-flash-1017 deepseek-v4.1-flash-1214 glm-5.2"),
    ]),
    ("proxystacks.com", &[
        ("low high max", "deepseek-v4.1-flash kimi-k3.1-pro"),
    ]),
    ("routellm.abacus.ai", &[
        ("", "claude-fable-5 claude-fable-5-1 claude-fable-5-2 claude-haiku-4-5-20251001 claude-haiku-5-5 claude-opus-4-5-20251101 claude-opus-4-6 claude-opus-4-7 claude-opus-4-8 claude-opus-5 claude-opus-5-5 claude-opus-5-5-fast claude-opus-5-6 claude-sonnet-4-6 claude-sonnet-5 claude-sonnet-5-5 claude-sonnet-5-6 deepseek-ai/deepseek-v4-flash-0731 deepseek-ai/deepseek-v4-pro-0813 deepseek-ai/deepseek-v4.1-flash-1017 deepseek-ai/deepseek-v4.1-flash-1214 elorian-labs/glimpse-1.0 gemini-3-flash-preview gemini-3-pro-image gemini-3.1-flash-lite gemini-3.1-pro-preview gemini-3.5-flash gemini-3.5-flash-lite gemini-3.6-flash gemini-3.7-flash gemini-3.8-flash gemini-4-argon gemini-4-carbon gemini-4-hydrogen gemini-4-neon gemini-helium google/gemma-4-31b-it gpt-5.1 gpt-5.2 gpt-5.3-codex gpt-5.4 gpt-5.4-mini gpt-5.4-nano gpt-5.5 gpt-5.6-luna gpt-5.6-sol gpt-5.6-terra gpt-6-astra gpt-6-luna gpt-6-sol gpt-6.1-sol gpt-6.1-terra gpt-6.2-astra gpt-6.2-sol gpt-6.3-astra grok-4.3 grok-4.5 grok-4.6 grok-4.7 mimo-v2.6-pro minimaxai/minimax-m3 minimaxai/minimax-m3.1-flash minimaxai/minimax-m4 mistral-5-flash mistral-5-nano moonshotai/kimi-k2.6 moonshotai/kimi-k3 moonshotai/kimi-k3.1-pro muse-ember-1.0 muse-spark-1.2 muse-spark-1.3 muse-wonder-1.0 openai/gpt-oss-120b qwen/qwen3.8-27b qwen/qwen3.8-flash-next qwen3.8-max qwen4-max thinkingmachines/inkling-2-small zai-org/glm-5.3 zai-org/glm-5.3-flash zai-org/glm-5.4"),
    ]),
    ("router.bumo.ai", &[
        ("", "claude-haiku-4-5"),
        ("none low medium high max", "claude-opus-4-6 claude-sonnet-4-6"),
        ("none low medium high xhigh max", "claude-haiku-5-5 claude-opus-4-8 claude-sonnet-5"),
    ]),
    ("router.hostinger.com", &[
        ("", "claude-fable-5 claude-haiku-4.5 claude-sonnet-4.6"),
        ("none low medium high xhigh max", "claude-opus-5"),
    ]),
    ("router.huggingface.co", &[
        ("", "deepseek-ai/deepseek-r1-0528 deepseek-ai/deepseek-v3.1 deepseek-ai/deepseek-v3.2 google/gemma-4-26b-a4b-it google/gemma-4-31b-it inclusionai/lingsante-3.1-air-vl liquidai/lfm2.5-24b-a2b minimaxai/minimax-m2.5 minimaxai/minimax-m2.7 minimaxai/minimax-m3 moonshotai/kimi-k2.5 moonshotai/kimi-k2.6 moonshotai/kimi-k2.7-code motif-technologies/motif-3 nvidia/nvidia-nemotron-3.5-lightning-30b-a3b-bf16 qwen/qwen3-14b qwen/qwen3-30b-a3b qwen/qwen3-32b qwen/qwen3.5-27b qwen/qwen3.5-35b-a3b qwen/qwen3.5-9b qwen/qwen3.6-27b qwen/qwen3.6-35b-a3b zai-org/glm-4.6 zai-org/glm-4.7 zai-org/glm-4.7-flash zai-org/glm-5"),
        ("low high max", "moonshotai/kimi-k3.1-pro"),
        ("minimal low medium high max", "thinkingmachines/inkling-2-small"),
        ("none high xhigh", "deepseek-ai/deepseek-v4-flash deepseek-ai/deepseek-v4-pro zai-org/glm-5.2"),
        ("none low high max", "deepseek-ai/deepseek-v4-flash-0731 deepseek-ai/deepseek-v4-flash-vision-exp deepseek-ai/deepseek-v4-pro-0813 deepseek-ai/deepseek-v4.1-flash-1017 deepseek-ai/deepseek-v4.1-flash-1214"),
        ("none low medium high xhigh", "xiaomimimo/mimo-v2.6-flash-mopd"),
        ("none minimal low medium high max", "thinkingmachines/inkling-2-mini"),
    ]),
    ("router.inference.ai.exchange", &[
        ("", "mimo-v2.6-flash"),
        ("low high max", "kimi-k3.1-pro"),
        ("none low high max", "deepseek-v4-flash-0731 deepseek-v4.1-flash-1017"),
    ]),
    ("router.requesty.ai", &[
        ("", "fugu-ultra"),
        ("none low medium high max", "claude-fable-5 claude-fable-5.1 claude-fable-5.2 claude-haiku-4-5 claude-haiku-5-5 claude-opus-4-5 claude-opus-4-6 claude-opus-4-7 claude-opus-4-8 claude-opus-5 claude-opus-5-5 claude-opus-5-6 claude-sonnet-4-5 claude-sonnet-4-6 claude-sonnet-5 claude-sonnet-5-5 claude-sonnet-5-6 deepseek-v4-flash deepseek-v4-flash-0731 deepseek-v4-pro deepseek-v4-pro-0813 deepseek-v4.1-flash deepseek-v4.1-flash-1017 deepseek-v4.1-flash-1214 ergo-1.0 gemini-3-pro-image gemini-3.1-flash-image gemini-3.1-flash-lite gemini-3.1-pro-preview gemini-3.5-flash gemini-3.5-flash-lite gemini-3.6-flash gemini-3.7-flash gemini-3.8-flash gemini-4-argon gemini-4-carbon gemini-4-hydrogen gemini-4-neon gemma-4-26b-a4b-it gemma-4-31b-it glm-5.1 glm-5.2 glm-5.3 glm-5.3-flash glm-5.4 gpt-5.3-codex gpt-5.4 gpt-5.4-mini gpt-5.4-nano gpt-5.4-pro gpt-5.5 gpt-5.5-pro gpt-5.6-luna gpt-5.6-sol gpt-5.6-terra gpt-6-astra gpt-6-luna gpt-6-sol gpt-6.1-sol gpt-6.1-terra gpt-6.2-astra gpt-6.2-sol gpt-6.3-astra grok-4.3 grok-4.5 grok-4.6 grok-4.7 hy4 hy4-flash kimi-k2.6 kimi-k2.7-code kimi-k3 kimi-k3.1-pro kimi-k3.1-pro-highspeed mimo-v2.5-pro mimo-v2.6-flash mimo-v2.6-pro minimax-m3 minimax-m3.1-flash mistral-large-4 mistral-medium-latest mistral-small-2603 muse-spark-1.3 muse-spark-open muse-wonder-1.0 nemotron-3-ultra-550b-a55b nemotron-3-ultra-nvfp4 nemotron-3.5-lightning-30b-a3b nvidia-nemotron-3-super-120b-a12b qwen3.5-27b qwen3.5-35b-a3b qwen3.6-plus qwen3.7-max qwen3.7-plus qwen3.8-2.4t-a95b qwen3.8-flash qwen3.8-flash-next qwen3.8-max qwen4-max seed-2.0-code seed-2.0-pro step-5-preview"),
    ]),
    ("router.sokkan.ch", &[
        ("", "qwen/qwen3.5-397b-a17b"),
    ]),
    ("synthorai.io", &[
        ("low high max", "deepseek-v4.1-flash"),
    ]),
    ("tinker.thinkingmachines.dev", &[
        ("", "moonshotai/kimi-k2.6 nvidia/nvidia-nemotron-3.5-lightning-30b-a3b-bf16 openai/gpt-oss-120b qwen/qwen3.5-397b-a17b qwen/qwen3.5-9b qwen/qwen3.6-35b-a3b"),
        ("low high xhigh", "qwen/qwen4-35b-a3b"),
        ("low medium high xhigh max", "thinkingmachines/inkling-small"),
        ("low medium xhigh", "qwen/qwen3.8-27b"),
        ("none low medium high xhigh max", "thinkingmachines/inkling-2-mini thinkingmachines/inkling-2-small"),
    ]),
    ("token-plan-ams.xiaomimimo.com", &[
        ("", "mimo-v2.6-flash mimo-v2.6-pro mimo-v2.6-pro-ultraspeed"),
    ]),
    ("token-plan-cn.xiaomimimo.com", &[
        ("", "mimo-v2.6-flash mimo-v2.6-pro mimo-v2.6-pro-ultraspeed"),
    ]),
    ("token-plan-sgp.xiaomimimo.com", &[
        ("", "mimo-v2.6-flash mimo-v2.6-pro mimo-v2.6-pro-ultraspeed"),
    ]),
    ("token-plan.maas.qianwenaiapi.com", &[
        ("", "glm-5 glm-5.1 kimi-k2.5 kimi-k2.6 kimi-k2.7-code minimax-m2.5 qwen3.6-flash qwen3.6-plus qwen3.7-max qwen3.7-plus"),
        ("high max", "deepseek-v4-pro"),
        ("low high max", "deepseek-v4.1-flash"),
    ]),
    ("token-plan.maas.qwencloudapi.com", &[
        ("", "glm-5 glm-5.1 kimi-k2.5 kimi-k2.6 kimi-k2.7-code minimax-m2.5 qwen3.6-flash qwen3.6-plus qwen3.7-max qwen3.7-plus"),
        ("high max", "deepseek-v4-pro"),
        ("low high max", "deepseek-v4.1-flash"),
    ]),
    ("token.sensenova.cn", &[
        ("high max", "deepseek-v4-pro"),
        ("none high", "deepseek-v4-flash glm-5.2"),
        ("none low high max", "deepseek-flash"),
    ]),
    ("tokenharbor.ai", &[
        ("", "deepseek-r1-0528 deepseek-v3.2 glm-5.1 kimi-k2.6 ling-3.1-flash ling-3.1-flash-1019 mimo-v2.5 mimo-v2.5-pro mimo-v2.6-flash mimo-v2.6-pro qwen3.5-27b qwen3.6-27b qwen3.6-flash qwen3.7-flash qwen3.7-max"),
        ("low high", "grok-4.7 muse-ember"),
        ("low high max", "deepseek-v4.1-flash deepseek-v4.1-flash-1017-fast deepseek-v4.1-flash-1214-fast kimi-k3-fast kimi-k3.1-pro"),
        ("low medium high max", "claude-sonnet-4.6"),
        ("low medium high xhigh", "claude-fable-5.1 gpt-6-astra gpt-6-astra-fast gpt-6-sol gpt-6-sol-fast gpt-6.1-sol gpt-6.1-sol-fast"),
        ("low medium xhigh", "qwen3.8-27b"),
        ("low xhigh", "glm-5.3-flash qwen4-max"),
        ("minimal low medium high max", "inkling-2-small"),
        ("none low medium high xhigh", "gpt-6-luna gpt-6-luna-fast gpt-6.1-terra gpt-6.1-terra-fast"),
        ("none low medium high xhigh max", "claude-haiku-5.5"),
    ]),
    ("tokenhub-intl.tencentcloudmaas.com", &[
        ("", "kimi-k2.6 mimo-v2.6-flash minimax-m3"),
        ("low high max", "kimi-k3.1-pro"),
    ]),
    ("tokenhub.tencentmaas.com", &[
        ("", "kimi-k2.6 kimi-k2.7-code kimi-k2.7-code-highspeed mimo-v2.6-flash mimo-v2.6-pro minimax-m3"),
        ("low high max", "deepseek-v4.1-flash kimi-k3.1-pro"),
        ("none low high max", "deepseek-v4-pro"),
    ]),
    ("vancine.com", &[
        ("", "minimax-m3 qwen3.8-flash"),
        ("low high max", "deepseek-v4.1-flash"),
    ]),
    ("www.xpersona.co", &[
        ("low medium high xhigh max", "claude-sonnet-4-6 gemini-3.5-flash gpt-5.4 gpt-5.4-mini gpt-5.5 gpt-5.6 gpt-5.6-sol gpt-5.6-terra"),
    ]),
    ("xxapi.ai", &[
        ("", "claude-haiku-4-5 claude-haiku-4-5-20251001"),
    ]),
    ("zenmux.ai", &[
        ("", "anthropic/claude-haiku-4.5 deepseek/deepseek-v3.2 google/gemini-2.5-flash-lite minimax/minimax-m2 minimax/minimax-m2.1 minimax/minimax-m2.5 minimax/minimax-m2.7 minimax/minimax-m2.7-highspeed minimax/minimax-m3 moonshotai/kimi-k2.6 moonshotai/kimi-k2.7-code moonshotai/kimi-k2.7-code-highspeed qwen/qwen3.5-flash qwen/qwen3.6-plus qwen/qwen3.7-max qwen/qwen3.7-plus volcengine/doubao-seed-2.0-code xiaomi/mimo-v2.6-pro z-ai/glm-4.5 z-ai/glm-4.5-air z-ai/glm-4.6 z-ai/glm-4.6v z-ai/glm-4.7 z-ai/glm-4.7-flashx z-ai/glm-5 z-ai/glm-5-turbo z-ai/glm-5.1 z-ai/glm-5v-turbo"),
        ("low high max", "deepseek/deepseek-v4.1-flash"),
        ("low medium high", "anthropic/claude-fable-5 anthropic/claude-opus-4.6 anthropic/claude-opus-4.7 anthropic/claude-opus-4.8 anthropic/claude-sonnet-4.6 anthropic/claude-sonnet-5 google/gemini-3-flash-preview google/gemini-3.1-flash-lite google/gemini-3.5-flash openai/gpt-5 openai/gpt-5.1 openai/gpt-5.2 openai/gpt-5.2-codex openai/gpt-5.3-codex openai/gpt-5.4 openai/gpt-5.5 qwen/qwen3.5-plus x-ai/grok-4.5"),
        ("max", "moonshotai/kimi-k3"),
        ("minimal low medium high", "bytedance/doubao-seed-1.8 bytedance/doubao-seed-2.0-lite bytedance/doubao-seed-2.0-mini bytedance/doubao-seed-2.0-pro bytedance/doubao-seed-code"),
        ("none low medium high", "x-ai/grok-4.3"),
    ]),
];
