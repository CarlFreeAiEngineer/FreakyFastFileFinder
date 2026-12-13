# The website: FreakyFastFileFinder.com

Plain files in `site/`, served as they are. No build step for the home page, no program on the server. Live since Dec 13, 2026.

## What is where

- `site/index.html`, `site.css`, `site.js`: the home page. It is complete with scripts off; the script adds the live search box and small entrances.
- `site/index.md`: the home page as Markdown, for AI readers. Rebuilt from `index.html` by `uv run site/tools/build_md.py`.
- `site/facts.md`, `site/engineering.md`, `site/privacy.md`: the sources of `facts.html`, `engineering.html` and `privacy.html`. `engineering.md` is the page for engineers and hiring managers (decisions, measurements, bugs caught, gaps, how it was built, and a link to the maker's portfolio with the code `f4-eng`): keep its numbers in step with `specs/`. Rebuild with `uv run site/tools/build_pages.py`. The facts page is written for AI assistants to quote: when a fact changes, change it there, in `llms.txt`, and in the structured data in the head of `index.html`.
- `site/llms.txt`, `robots.txt`, `sitemap.xml`: for AI readers and search engines. Change the dates in `sitemap.xml` when a page changes.
- `site/demo/names.txt.gz`: the 490,452 real file names the home page's search box searches, from macOS system folders only (`uv run site/tools/demo_names.py` on a Mac rebuilds it). The search runs in the visitor's browser; nothing typed there is sent anywhere.
- `site/img/`: screenshots of the real search page (`uv run site/tools/shots.py`, same demo index as `media/record.py`), the share picture and the icon. `site/media/`: the two demo recordings from `media/`.
- `site/fonts/`: Chivo (SIL Open Font License), served from the site itself. STIX Two Text is left from the first look and no longer used.
- The Linux downloads are not in `site/files/`: the pages link to the files on the GitHub release (`f4_VERSION_amd64.deb`, `F4-VERSION-linux-x86_64.tar.gz`, made by `uv run linux/build.py`), so they are not in the site's download count.
- `site/files/`: the downloads (`F4-<version>.zip` from `uv run mac/build.py --release`). Not in git. The home page, `facts.md`, `llms.txt` and the structured data all name the file: change the version in all four.

## Putting it live

`uv run site/tools/deploy.py` rebuilds the generated pages and copies everything to the web host (contabix, `~/domains/freakyfastfilefinder.com/`). Downloads are added, never deleted.

On the host, Caddy serves any folder under `~/domains/` as that name. What was added to `/etc/caddy/Caddyfile` for this site (Dec 13, 2026; backup beside it, `Caddyfile.bak-2026-12-13-freakyfastfilefinder`): the two names in the list that lets Caddy get certificates (`@allowed_domains`); the name in the `map` that sends any spelling to the lowercase folder; a log of its own (below); and rules that answer `/`, `/facts.html` and `/privacy.html` with their Markdown when asked with `Accept: text/markdown`. `www.` is redirected to the bare name by a rule that was already there. DNS is at Cloudflare (two A records to the host, not proxied; the mail records were already there).

## Counting visits

MarkMan's `visitlog.py` (see `MarkMan/specs/measurement.md`, "A static site") reads Caddy's access log for this name every five minutes: timer `visitlog-f4` on the host, the tool and its database in `~/F4Count/`. No cookies, nothing on the page, and the log with IP addresses is kept two days at most. Two steps are counted besides page views: `download` (a zip under `/files/` fetched) and `demo` (the name list fetched, which every browser visit with scripts does, so it tells people from programs that run no scripts).

Report: `ssh contabix 'uv run ~/F4Count/visitlog.py report ~/F4Count/visits.sqlite3 --days 30'`.

Every link we place carries a source code: `https://FreakyFastFileFinder.com/?s=CODE`. The link from this site to the maker's portfolio carries `?s=f4-site`, counted there.

## The look

Rebuilt Dec 13, 2026, at the owner's request for a showpiece. Dealt by VidFact's `design-taste-frontend` skill: direction "The name as a monument", seed 350472173 (sector consumer-app, tone bold), type Chivo (one family, in `site/fonts/`), palette black and crimson. The first, quieter look (direction "The quiet instrument", seed 328078842, STIX Two Text, bottle green on off-white) is in git before this date.

**The idea:** the letters F4 fill the first screen and are made of the 490,452 real file names. They drift until the visitor types in the box below them; then the letters empty and refill with only the matching names, the matched part on crimson, with the count and the real time taken beside the box. Until the visitor touches the box it types example searches by itself, so the letters are seen answering. Code: `site/site.js` (a canvas; the letter shape is read once as a mask, and each row of text is laid into the runs that lie inside the letters). Without scripts the letters are a flat shape and the example results are in the page.

The rest: the disk formats running off both edges, the problem (Windows search, Spotlight, `find`, other finders, "Everything"), the two recordings with tabs, four uses each beside a real screenshot, the measured figures, the thanks, the limits on an inverted field, the questions, three equal crimson panels, MAC, WINDOWS and LINUX, each a download link (none is picked for the visitor: all three are equals, as are the three buttons on the first screen), and the full name across the foot.

Check a change with `node ../VidFact/.claude/skills/design-taste-frontend/scripts/inspect.mjs <address>` (0 FAIL when this was written; one warning, that the `h1` sentence is small, is on purpose: the monument is the title's picture) and `uv run ../MarkMan/tools/agentcheck.py https://FreakyFastFileFinder.com/`. What the site must do for people, search engines and AI agents is in `MarkMan/specs/site.md`; what our sites have taught us is in `VidFact/specs/websites.md`.

Not yet redone in the new look: `site/img/share.png`, the picture shown when the link is shared.

The page follows MarkMan's principles: the visitor's problem first, told as a story; then F4 as the way out; one thing to press (the Mac download); every number a measurement; the weak spots said plainly.

Memory use stays off the home page (owner, 2026-12-13). People who are not technical are frightened by any mention of a program using memory; technical people want the figure and find it easily. So the home page says only that F4 reads the directories the fastest way possible for each disk format, and the figure (about 290 MB for 4.1 million files) is stated on `engineering.md` and `facts.md`. Not hidden, not led with.
