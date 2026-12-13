# The service: `f4 serve`

`f4 serve` loads the index, keeps it current from the change log, and answers on `127.0.0.1` only. Ctrl-C saves the index and ends it. Code: `src/serve.rs`. Front ends are meant to drive it through MCP.

## Finding the port

The service asks the system for any free port (port 0), so it never collides with anything. `-p PORT` forces one. A front end learns the port in one of two ways:

- **It started the service:** the first line `f4 serve` prints on standard output is one line of JSON: `{"port": N, "pid": P, "url": "http://127.0.0.1:N/", "mcp": "http://127.0.0.1:N/mcp"}`. Everything else goes to standard error.
- **It did not:** the same line is in `service.json` beside the index file (`f4 stats` shows the folder). The file is removed on a clean exit. A service that ends removes the file only if it still holds its own line. After a crash it is left behind, so confirm with `GET /status` before trusting it.

Only one service runs per index: a second `f4 serve` finds the first, prints its line and exits.

## The first read

The service answers from the first moment. If there is no index yet it reads all disks at the same time in the background, and each disk becomes searchable as soon as it is read. Until the last one is done, `/status` (and the `status` tool) reports `"indexing": true`, with `entries` counting what is searchable so far. It reports the same later, while a disk that was plugged in is being read in the background. The search page searches what is there and searches again as more arrives. The first read is a one-time cost, as in "Everything".

`--reload MINUTES` (default 10) sets how often disks that report no changes and keep no reliable folder dates (FAT, exFAT) are read again whole. The re-read goes into a separate table and is swapped in when done, so searches never wait for it.

## The search page

`GET /` is a single page (`src/ui.html`, built into the program) that searches on every keystroke: results, the match count and the time taken update as you type. Click a column to sort, scroll for more, arrow keys to pick, Enter to open, Ctrl or Cmd with Enter to show the file in its folder. Right-click a result for a menu: Open, Open containing folder, Copy full path, Copy name, Quick Look (macOS), Open in Terminal, Move to Trash. Picking a result (click or arrow keys) moves the keyboard from the search box to the list; there the Delete key (Backspace too) moves the picked file to the Trash. Typing a letter or Esc goes back to the box, where Delete only edits the words. `f4 ui` starts the service and opens this page. `/?q=words` starts with a search filled in.

`POST /open` with `{"path": ..., "reveal": true|false}` is what the page uses to open a file with its usual program or show it in the file manager. `POST /act` with `{"path": ..., "action": "quicklook"|"terminal"|"trash"}` previews the file, opens a terminal in its folder, or moves it to the Trash (`/usr/bin/trash` on macOS, the Recycle Bin through PowerShell on Windows, `gio trash` on Linux; only the macOS one has been tried, Dec 12, 2026). These two are the only requests that do anything besides read the index, and `trash` is the only one that changes a disk. Neither is offered as an MCP tool.

## Plain JSON

- `GET /search?q=WORDS&limit=100&offset=0&sort=name|path|size|date&desc=1&path=1` returns `{"total": N, "took_ms": T, "results": [{"path", "name", "folder", "size", "modified"}]}`. `modified` is seconds since 1970. `total` counts every match, so a front end can page with `offset`. Without `sort`, results come in index order, which is fastest.
- `GET /status` returns the number of entries and the indexed disks.

## MCP

`POST /mcp` takes JSON-RPC messages (one, or a list) and answers with JSON; there is no event stream. Tools: `search` (the same fields as above), `status`, and `open` (open a file with its usual program, or with `reveal`, show it in the file manager). To add it to Claude Code, start it on a fixed port (`f4 serve -p 7333`) and run `claude mcp add --transport http f4 http://127.0.0.1:7333/mcp`.

## Safety

File names are private, so:

- It listens on the loopback address only; other machines cannot reach it.
- A request whose `Host` or `Origin` header is not `localhost` or `127.0.0.1` is refused, so a web page on another site cannot query it through the user's browser.
- There is no HTTPS and no password. Any program running as any user on the same computer can query it. Add a token before using it on a shared machine.

## Measured

Mac, 4.1 million entries, Dec 9, 2026: a two-word search answers in 1 to 3 ms; listing everything sorted by size (the worst case) takes 28 ms; a file created on disk is findable within a second.
