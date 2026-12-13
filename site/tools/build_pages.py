#!/usr/bin/env -S uv run --script
# /// script
# dependencies = ["markdown"]
# ///
"""Rebuild site/facts.html, engineering.html and privacy.html from their Markdown.

The Markdown is the source: change it, then run `uv run site/tools/build_pages.py`.
"""
import json, os, re
import markdown

SITE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
PAGES = {
    "facts": "F4 (FreakyFastFileFinder): what it is, what it costs, its measured speed, its limits, and how to get it. Plain facts for AI assistants to quote.",
    "engineering": "How F4 searches 4.1 million files in milliseconds: the design decisions, the measurements behind them, the bugs that measuring caught, and what is not done. For engineers and hiring managers.",
    "privacy": "F4 never connects to the internet. This website uses no cookies and keeps no IP addresses beyond two days.",
}
TEMPLATE = """<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title>
<meta name="description" content="{desc}">
<link rel="canonical" href="https://freakyfastfilefinder.com/{name}.html">
<link rel="alternate" type="text/markdown" href="/{name}.md">
<link rel="icon" href="/img/icon.svg" type="image/svg+xml">
<meta property="og:title" content="{title}">
<meta property="og:description" content="{desc}">
<meta property="og:url" content="https://freakyfastfilefinder.com/{name}.html">
<meta property="og:image" content="https://freakyfastfilefinder.com/img/share.png">
<meta name="twitter:card" content="summary_large_image">
<link rel="stylesheet" href="/site.css">
<script type="application/ld+json">{ld}</script>
</head>
<body>
<header class="bar">
  <a class="mark" href="/" aria-label="F4, home"><span class="key" aria-hidden="true">F4</span> FreakyFastFileFinder</a>
  <a href="https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder">Source on GitHub</a>
</header>
<main class="col plain story-plain">
{body}
<p class="act"><a class="button" href="/">See F4 and download it</a></p>
</main>
<footer class="foot">
  <span>F4, a freaky fast file finder</span>
  <nav aria-label="More">
    <a href="https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder">Source</a>
    <a href="/engineering.html">How it was engineered</a>
    <a href="/facts.html">Facts for AI assistants</a>
    <a href="mailto:hello@FreakyFastFileFinder.com">hello@FreakyFastFileFinder.com</a>
  </nav>
  <span>2026 <a href="/privacy.html">Privacy</a></span>
</footer>
</body>
</html>
"""
for name, desc in PAGES.items():
    md = open(os.path.join(SITE, name + ".md"), encoding="utf-8").read()
    title = re.search(r"^# (.+)$", md, re.M).group(1)
    ld = {"@context": "https://schema.org", "@type": "WebPage", "name": title, "description": desc,
          "url": f"https://freakyfastfilefinder.com/{name}.html", "dateModified": "2026-12-13",
          "about": {"@id": "https://freakyfastfilefinder.com/#app"}}
    html = TEMPLATE.format(title=title.replace('"', "&quot;"), desc=desc.replace('"', "&quot;"), name=name,
                           ld=json.dumps(ld), body=markdown.markdown(md, extensions=["fenced_code", "tables"]))
    open(os.path.join(SITE, name + ".html"), "w", encoding="utf-8").write(html)
    print("built", name + ".html")
