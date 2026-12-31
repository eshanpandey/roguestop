# Privacy

RogueStop runs on your computer. It has no account, no server and no telemetry, and its maintainer receives nothing from it.

## What it reads

In Claude Code the plugin sees each prompt you send, each tool call before it runs and each tool result. It reads them to decide whether a call is safe and to copy files before they are deleted or overwritten. It may run `git` to see what could be lost.

## What it keeps, and for how long

Everything is in `~/.roguestop` (or the folder named by `ROGUESTOP_HOME`):

| What | Contains | Kept |
| --- | --- | --- |
| Log | Tool calls and verdicts. Values that look like secrets are masked, though not all secrets are recognised | Until you delete it |
| Session notes | Recent prompt text and details needed to judge later calls | Until you delete them |
| Undo copies | The files themselves, not encrypted, so they can hold secrets | Removed after 7 days, the next time a copy is saved or you run undo. At most 500 MB and 300 copies |

Delete the folder to remove everything.

## What it sends

Nothing, by default. If you turn on the [optional classifier](docs/CONFIGURATION.md#optional-classifier-stage) in your own policy, tool output and your request go to the model you chose: one on your own computer through Ollama or Prompt Guard, or Anthropic's API using your `ANTHROPIC_API_KEY`, under [Anthropic's privacy policy](https://www.anthropic.com/legal/privacy). Prompt Guard downloads its model from Hugging Face the first time.

## Questions

[Open an issue](https://github.com/eshanpandey/roguestop/issues/new/choose) with secrets removed, or [report privately](SECURITY.md).
