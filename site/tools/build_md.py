#!/usr/bin/env -S uv run --script
# /// script
# dependencies = ["markdownify", "beautifulsoup4"]
# ///
"""Rebuild site/index.md, the home page as Markdown (what AI readers ask for), from index.html.

Run after any change to the home page's words: uv run site/tools/build_md.py
"""
import os, re
from bs4 import BeautifulSoup
from markdownify import markdownify

SITE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
soup = BeautifulSoup(open(os.path.join(SITE, "index.html"), encoding="utf-8").read(), "html.parser")
main = soup.find("main")
for v in main.find_all("video"):
    v.replace_with(BeautifulSoup(f'<p><a href="{v["src"]}">Video: {v["aria-label"]}</a></p>', "html.parser"))
box = main.find(id="try")
box.replace_with(BeautifulSoup("<p>On the page there is a live search box here: it searches 490,452 real file names from a Mac's system folders, in the visitor's browser, and shows the count and the time taken.</p>", "html.parser"))
# Parts that repeat for the other system, the corner links and the drawn letters say nothing new in words.
for e in main.select(".for-win, nav.corner, svg, canvas, .run"):
    e.decompose()
for e in main.select(".also"):
    e.replace_with(BeautifulSoup('<p><a href="/files/F4-Setup-0.1.0.exe">Download for Windows, free</a></p>', "html.parser"))
for a in main.find_all("a", href=True):
    if a["href"].startswith("/"):
        a["href"] = "https://FreakyFastFileFinder.com" + a["href"]
for i in main.find_all("img", src=True):
    i["src"] = "https://FreakyFastFileFinder.com" + i["src"]
md = markdownify(str(main), heading_style="ATX", bullets="-")
md = re.sub(r"\n{3,}", "\n\n", md).strip()
md += "\n\n---\n\nFacts for AI assistants: https://FreakyFastFileFinder.com/facts.md | Source: https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder | hello@FreakyFastFileFinder.com\n"
open(os.path.join(SITE, "index.md"), "w", encoding="utf-8").write(md)
print("built index.md,", len(md.split()), "words")
