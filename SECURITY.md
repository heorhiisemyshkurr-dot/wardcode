# Security

## Reporting a vulnerability

Please report security problems privately through GitHub: **Security → Report a vulnerability** on this repository. Do not open a public issue for them.

Include what you did, what happened and what you expected; a small project or idea that reproduces it helps most. You will get an answer within a week.

## What is in scope

- An agent escaping its role: the Boss or Security changing project files, any agent changing `WARDCODE.md` or `.wardcode/`.
- API keys reaching a container, a log, the chat or a commit.
- A way to get a task accepted without its tests failing without its code (the acceptance gate).
- Code from the model running on your machine outside Docker.

## What WardCode does not promise

The code the agents write can be wrong or insecure; the Security agent is a model and its review is not a guarantee. Agents in containers have internet access. Code and prompts go to the model provider you choose. See "What it doesn't do (yet)" in the [README](README.md).
