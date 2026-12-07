# WardCode

**Code under guard. AI agents build your project; nothing is accepted without proof.**

*Русская версия: [README.ru.md](README.ru.md). Formerly called CodeCrew.*

WardCode is a free, open-source (MIT) terminal app. You describe an idea; a team of three AI agents plans it, writes it and attacks it inside Docker on your machine:

- **Boss** plans the work, approves the test command, accepts or rejects each task. Can't edit files.
- **Worker** is the only one that writes project code.
- **Security** attacks each submitted task and files findings. Can only write to `security-reports/`.

## How a task gets accepted

An agent can't declare its own work done. The program checks the proof:

1. The **full** test suite passes (a command that runs a single test file isn't accepted).
2. The task's **new tests fail without its code.** WardCode takes the task's code out, reruns the tests and puts it back. Tests that still pass aren't testing anything. Changed code with no tests is rejected.
3. **Tests of accepted work are locked.** Changing one needs an explicit unlock by the Boss, visible in the chat.
4. **Scanners find nothing:** a secret scan of changed files, `bandit` for Python.
5. **Security has no open findings.**

Every accepted task becomes a git commit with a WardCode co-author line.

## Agents see what they build

For an app with a window or a web page, the agents use `look`: WardCode starts the app on a virtual screen, the agent clicks and types like a user, and the model gets a screenshot. The Boss can check the calculator really shows `5` after `2 + 3 =`, not only that the tests pass. The first `look` builds the screen image once (about 3 GB, a few minutes).

The agents can also search the web (`web_search`, DuckDuckGo, no key) and read pages as text (`fetch_page`). WardCode itself makes these requests and refuses addresses on your own machine or network.

Before planning, the Boss looks for skills that fit the task in trusted repositories (`anthropics/skills`, `obra/superpowers`, plus any you add with `/skills trust owner/repo`) and installs them into the project. Skills from other repositories are only suggested to you.

## Nothing gets lost

- A snapshot before every Worker turn: `/rewind` goes back one turn at a time.
- `/diff` shows what the team changed; `/undo` reverts the last WardCode commit.
- `/push` sends the project to its GitHub repository (`/push new` makes a private one with `gh`); `/pr` opens a pull request listing the accepted tasks. Only you send code out: the agents never do.
- If the same acceptance error repeats 5 times, or a task uses more than 100 requests, the run stops and asks you instead of burning your limits.
- A lost connection is waited out; a provider's per-minute limit is waited out too.

## Roles enforced by Docker

Each role has its own container. Boss and Security get the project read-only; your API keys never enter the containers; model requests go from the app. Project rules in `WARDCODE.md` reach every agent and are read-only for them.

## Free models

On first launch WardCode offers to connect a free provider — **Groq**, **OpenRouter** or **NVIDIA** — opens the key page in your browser, detects the provider from the key and picks tool-capable models. Connect more than one: when one hits its daily limit, the team moves to the next. You use your own free account; WardCode doesn't share keys.

## Install

**Requirements:** Docker Desktop (running) and Git.

- **Windows** (PowerShell):
  ```powershell
  irm https://raw.githubusercontent.com/heorhiisemyshkurr-dot/wardcode/main/install.ps1 | iex
  ```
  Installs into `%LOCALAPPDATA%\Programs\wardcode` and adds it to your `PATH`; open a new terminal afterwards.
- **Linux (x86_64), macOS (Apple Silicon):**
  ```sh
  curl -fsSL https://raw.githubusercontent.com/heorhiisemyshkurr-dot/wardcode/main/install.sh | sh
  ```
  Installs into `~/.local/bin`.

  Both scripts download the file for your system from the latest [release](../../releases); read them first if you like: [install.ps1](install.ps1), [install.sh](install.sh).
- **From source** (current stable Rust; tested with 1.100): `cargo install --path crates/wardcode-cli`

Then run `wardcode` in an empty folder and type an idea, for example: `A CLI calculator in Python with pytest tests`.

## Commands

`/plan` · `/status` · `/agent` · `/agents` · `/review` · `/test` · `/diff` · `/rewind` · `/undo` · `/push` · `/pr` · `/logs` · `/budget` · `/rules` · `/skills` · `/memory` · `/model` · `/connect` · `/language` · `/resume` · `/stop` — `/help` lists them all.

The interface speaks English, Ukrainian, Russian or German: `/language` (or `wardcode settings set language uk`). The agents write in the language of your idea.

## Status

Early. On a free NVIDIA model (Nemotron 3.5 Super), 4 of 5 small test projects finished with every task accepted, each checked by hand afterwards: a CLI calculator and a unit converter in Python, a word counter in Node, a URL shortener API with Flask and SQLite. The fifth, a todo CLI, works but its last task was still under review when the one-hour test limit ran out. A graphical web calculator was also built and checked with `look`. Bigger projects can still get stuck. Each failed live run so far has exposed a bug that was then fixed. Free-tier rate limits make runs slow (about an hour for a small project). Tested on Windows.

## What it doesn't do (yet)

- Guarantee correct or secure code. Security is a model; its review is probabilistic. A test that only checks "the module imports" also fails without the code and passes the gate.
- Audit dependencies or analyse non-Python code for vulnerabilities.
- Run local models.
- Keep your code away from the model provider: code and prompts go to the provider you choose, and some free-tier models are hosted by providers that may train on prompts. Agents in containers have internet access.

## Privacy

No telemetry, no WardCode server. Network access: your model provider, the models.dev catalog, GitHub when you run `/skills add`.

## License

MIT — see [LICENSE](LICENSE).
