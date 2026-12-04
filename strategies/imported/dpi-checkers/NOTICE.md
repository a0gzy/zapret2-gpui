# dpi-checkers suite (snapshot)

`suite.v2.json` is a snapshot of the TCP 16-20 checker target list from
https://github.com/hyperion-cs/dpi-checkers (Apache-2.0), file
`ru/tcp-16-20/suite.v2.json`, taken 2026-12-04. The program downloads the
current list from https://hyperion-cs.github.io/dpi-checkers/ru/tcp-16-20/suite.v2.json
and uses this copy only when the site is unreachable. The same list is used by
Flowseal's `utils/test zapret.ps1` ("DPI checkers" mode).

The domain sets for the standard test (YouTube, googlevideo, Discord, Telegram,
social, Cloudflare, general) follow the site-check lists of ByeByeDPI
(https://github.com/romanvht/ByeByeDPI, app/src/main/assets/proxytest_*.sites).
