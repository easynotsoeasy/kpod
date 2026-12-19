# kpod

## A podcast player for an e-ink Kindle.

kpod turns a jailbroken Kindle into a podcast player. In personal queue mode,
`kpod.qingshan.dev` indexes subscribed feeds, prepares transcripts, and
publishes a private queue feed. The Kindle downloads MP3 episodes and plays
them through a paired Bluetooth speaker. The page shows the episode, queue,
and a transcript that follows playback, with controls laid out for an e-ink
screen. It targets a Kindle Oasis 10th generation (`kindlehf`, firmware 5.16.x)
with [KPM](https://github.com/KindleModding/KPM) installed.

## This fork

This fork targets firmware 5.17+ (`kindlehf`, with `gst-launch-1.0`) and is
used on a Paperwhite 12 with firmware 5.20. It adds:
- a Sync button and manual-only queueing
- seeking and a sleep timer
- earbud play/pause
- episode details with chapters, including approximate chapters from YouTube
- cover art

See the [changelog](#changelog-this-fork).

<table>
<tr>
<td align="center"><a href="docs/screenshots/player.png"><img src="docs/screenshots/player.png" width="250" alt="Player"></a><br><sub>Player with art and chapter line</sub></td>
<td align="center"><a href="docs/screenshots/up-next.png"><img src="docs/screenshots/up-next.png" width="250" alt="Up next"></a><br><sub>Up next with episode art</sub></td>
<td align="center"><a href="docs/screenshots/details-chapters.png"><img src="docs/screenshots/details-chapters.png" width="250" alt="Details with chapters"></a><br><sub>Details: chapters from the MP3</sub></td>
</tr>
<tr>
<td align="center"><a href="docs/screenshots/details-youtube.png"><img src="docs/screenshots/details-youtube.png" width="250" alt="Details with YouTube chapters"></a><br><sub>Details: YouTube chapters (≈)</sub></td>
<td align="center"><a href="docs/screenshots/sleep.png"><img src="docs/screenshots/sleep.png" width="250" alt="Sleep timer"></a><br><sub>Sleep timer</sub></td>
<td></td>
</tr>
</table>

> **Local build.** Versions are `0.6.25-easy.N`, installed by hand. KPM still
> records it as 0.6.25, so `kpm upgrade` or `kpm install kpod` would replace
> it with upstream.

![kpod feature tour](docs/kpod-demo.gif)

The demo is captured from a real Kindle Oasis. It shows the player and
transcript, queue and position picker, Explore search, page and feed pickers,
and Compact view. It also explains episode submission and queue preparation.

## What you need

- A KPM-compatible jailbroken Kindle.
- A kpod `.kpkg` built for `kindlehf`.
- Wi-Fi, for feeds, episodes, and transcripts.
- A paired Bluetooth speaker or headphones. Pair it in Kindle Settings.
  The player can reconnect that speaker; it does not pair a new one.
- An OPML file or shows subscribed through the server queue CLI.

kpod plays MP3 episodes. Other enclosures can appear in Explore and are
marked unavailable.

## Install

Install the `.kpkg` with KPM, then open **kpod** from the Kindle Home screen.

```text
;kpm install kpod
```

To start from an OPML export, copy it to:

```text
/mnt/us/kpod/var/subscriptions.opml
```

For a server queue, add or remove shows and refresh their feeds from the
repository with `./tools/kpod-transcript/kpod.sh feeds`. Run `kpod.sh help`
for all feed, queue, transcript, and submitted-episode commands.

To use the prepared queue, set `queueUrl` to the private `/queue.xml` URL and
`queueToken` to the separate device token in `/mnt/us/kpod/var/config.json`.
The Kindle then syncs that one feed, searches the server catalog, and sends
Add, Remove, and Move actions to the server. An added episode shows
**Preparing transcript** until a feed transcript has been cached or Whisper
finishes one; only ready episodes appear in the playing queue. New episodes
enter position 2 while the first episode is in progress, including when
paused, and position 1 when it is unplayed or finished. The local OPML and
downloads remain on the Kindle so switching back does not erase them.

## Listening

The player shows the show's cover art, the episode title, the current
chapter (when the episode has chapters), the show name, a progress bar, and
the played time next to the episode length.

| Control | Action |
| --- | --- |
| Rewind / forward | Skip 15 seconds |
| −10m / −5m / +5m / +10m | Skip by minutes |
| Progress bar | Tap to jump to that point |
| Sync | Refresh feeds and download Up next; tap again to stop |
| Sleep (moon) | Sleep timer: 15–90 minutes, end of episode, end of chapter, or off |
| Play | Play or pause the current episode |
| Bluetooth | Connect the paired speaker, or disconnect it |
| Details (ⓘ) | Show notes and chapters; also on each Up next and Explore row |
| Up next | The play queue |
| Explore | Search episodes and filter by show |
| Compact | Hide the title and progress row |

Details shows the episode's date, length, chapters, and show notes, a page
at a time (the page buttons turn pages). Tap a chapter to play from it.
Chapters come from the feed's chapter file, else chapter marks in the
downloaded MP3, else timestamps in the show notes such as `(12:34) – Topic`,
else (for shows set up below) the matching YouTube video's description.
Show notes are saved during Sync, so tap Sync once after installing.

### Chapters from YouTube

Some shows publish chapters only in their YouTube video descriptions.
kpod can use those for shows you map in `config.json`:

```json
"youtubeChapters": {
  "https://feeds.megaphone.fm/STU4418364045": "UCEcrRXW3oEYfUctetZTAWLw"
}
```

Each line maps a podcast feed URL to a YouTube channel ID. Shows without a
line are skipped. To add a show:

1. Copy the show's feed URL exactly as it appears in
   `/mnt/us/kpod/var/subscriptions.opml` (its `xmlUrl`).
2. Find the channel that posts the full episodes. On its YouTube page, open
   the channel description ("more"), tap **Share channel**, then **Copy
   channel ID**. The ID starts with `UC` and has 24 characters. (In a
   browser you can also view the page source and search for `channelId`.)
3. Check the channel: open
   `https://www.youtube.com/feeds/videos.xml?channel_id=<ID>`. Full episodes
   should list timestamps such as `00:12:10 - Topic` in their
   `media:description`.
4. Add the line and tap Sync (no restart needed).

During Sync kpod reads each mapped channel's public feed once (its latest
15 videos; no API key, no page scraping, no audio). An episode matches a video
published within a day of it whose description has timestamps. If several
match, the closer title wins. If the titles don't settle it, the episode gets
no YouTube chapters. Matches are saved in `/mnt/us/kpod/var/notes/`, so they
stay after the video leaves the feed. YouTube chapters are only used when
the feed, the MP3, and the show notes have none. Details marks them "≈ from
YouTube": the podcast's inserted ads are not in the video, so chapters after
an ad break can start a few minutes early.

Cover art is fetched during Sync: each show's cover, plus the episode's own
image for queued and downloaded episodes that have one. A downloaded episode
whose show has no cover uses the picture in its MP3. Each image is shrunk
once to a small grayscale thumbnail in `/mnt/us/kpod/var/art/` (at most
20 MB) and fetched again only when its address changes. Art shows in the
player, small on Up next and Explore rows, and in Details; compact view
hides the player's art.

The line under the player is the transcript. It follows playback. The
highlighted sentence is underlined. Feed transcripts (plain text, WebVTT,
SRT, or JSON) are used when the feed provides one.

The sleep timer runs in the background service, so it works with the screen
off. It fades out over the last 10 seconds, stops, saves the position a little
earlier (`rewindOnResume`), and lets the Kindle sleep. End of episode does not
start the next one. A timer keeps counting while paused; if it runs out
then, it just turns off. Choose Off to cancel it.

Bluetooth earbud buttons control playback, also with the screen off. A tap
plays or pauses; taking an earbud out pauses (and putting it back in resumes,
on earbuds that send play for it). Putting the earbuds away, or any other
loss of the Bluetooth audio link, pauses and saves the position. kpod does not
resume on reconnect. Next/previous gestures are ignored.

While audio is playing, kpod defers system suspend after the screen saver
appears. The screen can stay off during playback. Stopping playback releases
the deferral; a crashed player leaves at most a 30-second deferral.

A status message sits under the buttons and does not move them. It is hidden
when there is nothing to report.

## Transcript service

Leave `transcriptApi` empty in `/mnt/us/kpod/var/config.json` and kpod only
uses transcripts from the feed. To generate the rest, point it at a service
that speaks this contract:

```text
GET {transcriptApi}?url={audio}&id={episode}
```

- `200` with WebVTT, SRT, JSON, or plain text: the transcript is ready.
- `503`: still working. kpod keeps asking and shows it when it arrives.
- `502`: the job failed.

The TypeScript [`tools/kpod-transcript/`](tools/kpod-transcript/) service runs
on [celld](https://github.com/denoland/celld). A Durable Object stores jobs and
cached WebVTT; a runner on your server pulls jobs and runs
[whisper.cpp](https://github.com/ggerganov/whisper.cpp). It accepts audio URLs
and Apple Podcasts episode pages. See the service README for setup, deployment,
and the Kindle `transcriptApi` URL.

The same tool can create a private YouTube podcast: submit a video URL with
`./tools/kpod-transcript/submit-youtube.sh`, and the runner downloads audio,
transcribes it, and publishes an MP3, WebVTT, and RSS item. See the
[YouTube podcast setup](tools/kpod-transcript/README.md#private-youtube-podcast).
It can also publish individual podcast episode pages into **My Podcast
Episodes**; see [submitted podcast episodes](tools/kpod-transcript/README.md#submitted-podcast-episodes).
The publisher also hosts the personal queue API and private RSS feed; see its
[queue setup](tools/kpod-transcript/README.md#prepared-playing-queue).

## Settings

`/mnt/us/kpod/var/config.json` also accepts:

| Key | Default | Meaning |
| --- | --- | --- |
| `autoQueueLatest` | `true` | OPML sync queues each show's newest episode. `false` leaves Up next to you; sync still refreshes Explore and downloads what is queued. |
| `gst` | `""` | Audio sink. Empty tries `gst-launch-0.10`, then `gst-launch-1.0`. `"1.0"` prefers 1.0. |
| `rewindOnResume` | `30` | Seconds to step back when the sleep timer stops playback. |
| `headsetControls` | `true` | Earbud play/pause buttons control kpod. |
| `pauseOnDisconnect` | `true` | Pause when the Bluetooth audio link drops. |
| `debugLog` | `false` | Log extra detail, such as ignored earbud commands. |
| `showArt` | `true` | Fetch and show cover art. Restart kpod after changing it. |
| `youtubeChapters` | `{}` | Podcast feed URL → YouTube channel ID for approximate chapters; see [Chapters from YouTube](#chapters-from-youtube). |

## Storage and upgrades

Subscriptions, config, the catalog, and the queue live in `/mnt/us/kpod/var/`.
Episode files live in `/mnt/us/kpod/episodes/`. Both survive a kpod upgrade.
Back them up before a Kindle reset.

KPM reinstalls a package only when its version changes.

## Troubleshooting

- Empty queue: confirm the configured feeds and Wi-Fi connection.
- `mp3 only`: that enclosure is not MP3.
- No sound: the speaker must be paired in Kindle Settings. Use the Bluetooth
  button to connect it, then play again. If the Kindle reports the speaker
  is not in range, disconnect it from other devices and power-cycle it.
- A stale screen: reopen kpod from Home. That restarts the background service.

## Build

```sh
just toolchain   # once: kindlehf gcc and a liblipc link stub
just test        # host tests; does not link the Kindle daemon
just package     # dist/kpod_<version>_kindlehf.kpkg
```

`just package x.y.z` sets the package version. The daemon links `liblipc`,
which exists only on the Kindle, so `cargo build` of `kpodd` on the host is
not a supported check. `cargo test -p kpod --lib` runs the portable logic.

`just publish` uploads the package to a KPM catalog. The default remote is
`https://github.com/qingshan/kindle.git`. Override it with
`KINDLE_CATALOG_REPO`. A private catalog needs `KINDLE_CATALOG_TOKEN`.

`just e2e` runs the host page suite. It does not need a Kindle. `just demo`
records a tour of the installed player and encodes `dist/demo/kpod-demo.mp4`.
The README tour is `docs/kpod-demo.gif`, copied from that render. The Kindle
SSH host is `kindle`; override it with `KINDLE_E2E_HOST`. The tour does not
sync, play, or edit the queue. See [docs/e2e.md](docs/e2e.md).

## Changelog (this fork)

| Version | Change |
| --- | --- |
| easy.1 | Falls back to `gst-launch-1.0`; Sync button with sync beside playback; `autoQueueLatest` |
| easy.2–4 | Tap-to-seek bar and minute seek row; page reloads after an upgrade |
| easy.5–6 | Sleep timer with fade and rewind; it keeps running through pause |
| easy.7 | Earbud play/pause and pause on Bluetooth disconnect |
| easy.8–10 | Details overlay with show notes and chapters; player chapter line; end-of-chapter sleep |
| easy.11–12 | Cover art in the player, rows, and Details |
| easy.13 | Approximate chapters from mapped YouTube channels (`youtubeChapters`) |
| easy.14 | Removed the `debugSleep` test option |

## License

Code is MIT. See [LICENSE](LICENSE).

The player icons use JetBrains Mono Nerd Font, which is covered by the
[SIL Open Font License](kpm/waf/fonts/OFL.txt), not the MIT license.

## Publishing

Build with `just package <version>` and upload the `.kpkg` to the matching
GitHub Release (`v<version>`). Then run `just publish <version>` to update
the shared KPM catalog with the release download URL. Package archives stay
in GitHub Releases; only their URLs are stored in the catalog. The release
workflow can update the catalog when `KINDLE_CATALOG_TOKEN` is configured.
