# Search language

The same on the command line, over HTTP (`q=`) and through MCP. Upper and lower case never matter. Code and tests: `src/search.rs`.

| Form | Meaning |
|---|---|
| `budget 2026` | Every word must appear in the file name, in any order |
| `"budget notes"` | Quotes keep a space inside one word |
| `docs/budget` | A word with a slash is looked for in the whole path |
| `path:docs` | This word may be in the name or in any folder above it |
| `!draft` | Must not match (works with every other form) |
| `*.txt`, `b?g*` | `*` (any run) and `?` (any one byte) make a pattern for the whole name |
| `ext:jpg;png` | The name ends in one of these file types |
| `regex:^img_\d+\.jpe?g$` | Regular expression on the file name |
| `pathregex:src/.*test` | Regular expression on the whole path |

**Match path** is an option, off by default, as in "Everything": `f4 -p`, `path=1` over HTTP, `"path": true` in MCP. With it on, every word, pattern and regular expression is tested against the whole path instead of the name.

On the command line the shell eats quotes, `!`, `*` and `?`, so wrap the query: `f4 '"budget notes" !draft'`.

How it stays fast: the longest piece of plain text that every match must contain drives the scan, and the other tests run only on the few names that contain it. A query with no such piece (only `!word`, only path words, or several file types) has to test every entry: about 30 to 80 ms for 4 million entries, against 1 to 2 ms otherwise.

Regular expressions use the Rust `regex` library's syntax (no look-around or back-references, in exchange for never running slowly on a hostile pattern). They ignore case like everything else; put `(?-i)` at the start to make one exact. To put a space in one, quote it: `regex:"a b"`. Combine a regular expression with a plain word when you can: the word drives the fast scan and the expression runs only on what is left.

Not there yet, compared with "Everything": `|` for "or" between words, and filters on size and date.

Measured (Mac, 4.1 million entries, Dec 9, 2026): a regular expression alone 64 ms; with a plain word beside it 2 ms; a path expression alone 250 ms (building 4 million full paths is the cost; caching folder paths would cut it).

Match path, same machine: plain words 14 to 23 ms (one fast name scan per word, then one pass down the table to hand each folder's match to everything inside it); a regular expression on the path about 200 ms. The defaults are the forms that answer in 1 to 2 ms; anything slower is something the user asks for.
