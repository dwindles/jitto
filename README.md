<p align="center"><img src="pictures/logo.png" width="180" height="180" alt="the jitto logo"></p>

# jitto

a coding agent for windows that runs on ur own pc, written in rust. by [holdonquietly](https://holdonquietly.com)

![jitto showing an edit before it saves it](pictures/edit.png)

open a folder, say what u want, n it reads the code, makes the change, runs ur tests n fixes what it broke. it asks before every edit n command unless u tell it not to. no account, no usage limit, ur code stays on ur pc.

depending on ur pc its comparable to claude code. it works the same way, but the model runs on ur own pc, so how smart it is comes down to how much memory u have. the best claude models r still ahead. [heres what each pc gets](#the-models).

jitto (じっと) is japanese for staying still, or watching something closely.

## download

**[download jitto for windows](https://github.com/dwindles/jitto/releases/latest/download/jitto-windows.zip)** (26 mb). unzip it anywhere n open `jitto.exe`, theres nothing to install.

the app isnt signed, so windows may say it doesnt know it. hit more info, then run anyway.

## what u need

- windows 10 or 11, 64 bit
- 16 gb of memory for the smaller models, 32 gb and an 8 gb graphics card for the good one. theres bigger ones for pcs with 48 to 384 gb
- 3 to 304 gb of free space, depends on the model. an ssd helps a lot
- a graphics card makes it faster but u dont need one

## first time

1. open `jitto.exe`. keep the `engine` folder next to it
2. pick a model. it marks the one that fits ur pc n downloads it from hugging face, once
3. open a project n type what u want

the first message is slow cause the model has to load. it stays loaded till u close the app.

if the window doesnt open on windows 10, get microsofts [webview2 runtime](https://developer.microsoft.com/microsoft-edge/webview2/). windows 11 already has it.

## the models

| ur pc | what it picks | download |
|---|---|---|
| 8 gb | qwen3.5 4b | 2.7 gb |
| 16 gb | qwen3.5 9b | 5.6 gb |
| 32 gb + an 8 gb card | qwen4 35b | 29.9 gb |
| 48 gb, or 32 gb + a 12 gb card | qwen4 35b, large | 35.2 gb |
| 64 gb | qwen4 35b, extra large | 50.9 gb |
| 96 gb, or 64 gb + a 32 gb card | qwen3.8 flash next | 83.9 gb |
| 192 gb, or 128 gb + a 32 gb card | glm 5.3 flash | 147.5 gb |
| 256 gb | deepseek v4.1 flash | 222.9 gb |
| 384 gb | deepseek v4.1 flash, large | 303.7 gb |

the models page looks at ur memory, graphics card n free space n shows what fits. u can change em to see what another pc could run.

these r abliterated, so their habit of refusing was taken out. they do what theyre asked even when they shouldnt, so read what they do. the official qwen ones r in the list too if u want those. each model has its own licence. theyre mit or apache 2.0, except qwen3.8 flash next, which has rules for companies that sell access to it.

ive only run qwen4 35b (29.9 gb) here, my pc cant fit the bigger ones. if a big one doesnt load for u, open an issue n tell me. none of em r as good as the best paid ones.

## what it does

- **plan first**: shows u a plan before it touches anything
- **tests**: runs ur projects tests after editing n fixes what fails
- **second look**: rereads its own change from scratch n fixes what it got wrong
- **real manuals**: get the docs for what u use from devdocs.io n it looks stuff up instead of guessing
- **notes**: when it learns something about ur project it writes it down. u can read n change em
- **undo**: one button puts back every file the last request edited. files u changed since are left alone
- **ur own models**: any `.gguf` that llama.cpp runs. ollama, lm studio n anything that speaks the openai format work too
- **looks**: light or dark, any font on ur pc, n it can take its colours from any picture u give it. every project can have its own

| | |
|---|---|
| ![a finished request](pictures/done.png) | ![the look settings](pictures/look.png) |

## watch out for

- **commands arent fenced in.** edits cant leave the project folder, but a command u allow can do anything u can do. it warns u about ones that look like they delete files, use the internet or leave the project. it wont catch every one, so read em
- undo covers its edits, not what a command did. use git too
- local models mess up more than the big paid ones. read the changes
- its only been run on one windows 11 pc so far

## where stuff is kept

settings, chats n notes r in `%APPDATA%\jitto`. downloaded models r in `%LOCALAPPDATA%\jitto`. delete both n the app folder n its all gone.

it only goes online when u download a model or a manual, or allow a command that does.

## build it

u dont have to, the download is [up here](#download). if u want to anyway, u need rust with the msvc tools, n a [llama.cpp release](https://github.com/ggml-org/llama.cpp/releases) for windows with vulkan, unpacked into `engine\b13759`.

```
cargo test
.\package.ps1
```

that makes the zip in `dist`. `examples\headless.rs` runs one request with no window.

## made with

[llama.cpp](https://github.com/ggml-org/llama.cpp), tao n wry. their licences come in the `licences` folder of the zip.

the code is [mit](LICENSE). the logo n the pictures in `web`, `assets` n `pictures` arent part of that.
