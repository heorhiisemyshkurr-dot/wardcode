# Бесплатные провайдеры моделей (проверка 2026-11-23)

Нужно: OpenAI-совместимый API (подключение у нас — одна запись в `providers.rs`), вызов инструментов, честный бесплатный лимит. Цифры из сторонних сайтов противоречат друг другу — помечено, где источник официальный.

| Провайдер | Бесплатно | Лимиты | OpenAI-совместим | Инструменты | Вывод |
|---|---|---|---|---|---|
| **NVIDIA NIM** (build.nvidia.com) | ключ без оплаты | 40 запросов/мин (много тем на форуме NVIDIA), дневной лимит не опубликован; «для прототипов», вручную не повышают | да, `integrate.api.nvidia.com/v1` (по форуму) | официально не подтверждено, проверить на нашей задаче | **лучший кандидат** |
| Google Gemini (AI Studio) | да | официальные цифры только в AI Studio; сторонние: 20–1000 запросов/день на модель, в дек. 2025 урезали | есть отдельная совместимость (в найденном не подтверждена) | есть у Gemini | кандидат №2 |
| Mistral (план Experiment) | да | официально: 1 запрос/с, 500k токенов/мин; нужен телефон, данные могут идти на обучение | близко к OpenAI | да | кандидат №3 |
| Z.ai GLM-4.5-Flash | да (официально «Free») | ~1 запрос/с; есть страница об объявленном выводе модели | по сторонним — да | по сторонним — да | рискованно |
| Groq | да (уже есть) | ~200k токенов/день и 8k/мин на модель | да | да | уже подключён |
| OpenRouter | да (уже есть) | 50 запросов/день; 1000 после покупки $10 кредитов | да | да | уже подключён |
| Cerebras | **нет** | официально: бесплатного уровня нет; бесплатный открытый доступ закрыт 2026-07-21; пробные $5 после карты | да | — | не подходит |
| SambaNova | скорее нет | с 2026-08-14 нужна карта и покупка кредитов (по снимку UsagePricing) | да | — | не подходит |
| GitHub Models | неясно | по двум сторонним сайтам выключен 2026-07-30, официально не подтверждено | — | — | не подходит |
| Cloudflare Workers AI | 10 000 «нейронов»/день | мало для агентов | свой формат | — | не подходит |

Источники:
- NVIDIA: https://forums.developer.nvidia.com/t/api-rate-limit-increase-is-not-granted-by-requesting-it-here/368420 , https://forums.developer.nvidia.com/t/request-for-nvidia-nim-api-rate-limit-increase-40-200-rpm-for-opencode-integration/377100
- Gemini: https://ai.google.dev/gemini-api/docs/rate-limits , https://discuss.ai.google.dev/t/gemini-api-rate-limits-free-tier/125968
- Mistral: https://help.mistral.ai/en/articles/225174-what-are-the-limits-of-the-free-tier
- Z.ai: https://docs.z.ai/guides/llm/glm-4.5 , https://freellm.net/models/z-ai-zhipu-ai/glm-4-5-flash-retirement-announced
- Cerebras: https://inference-docs.cerebras.ai/support/rate-limits , https://claudelog.com/faqs/is-cerebras-free/
- SambaNova: https://www.usagepricing.com/blueprint/activity/sambanova-2026-08-14-free-credit-grant-dropped
- GitHub Models: https://docs.github.com/en/github-models/use-github-models/prototyping-with-ai-models , https://fast.io/resources/github-models-rate-limit/
- Обзоры: https://dev.to/tariqnasser/free-llm-api-tiers-in-october-2026-whats-left-and-how-i-chain-them-227l , https://agentdeals.dev/free-llm-apis
