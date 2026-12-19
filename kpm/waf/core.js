/*
 * Kpod podcast-player WAF.
 *
 * ES5 only (Mesquite runs an old WebKit - no const/let/arrow functions/
 * template literals/Promises). Talks to the device in two ways:
 *
 *   1. One-way commands via the kpodd LIPC service (dev.qingshan.kpodd):
 *      kindle.messaging has no synchronous "call and get a result back"
 *      API, so ops are sent as JSON on the `cmd` property and the daemon
 *      pushes them onto its dispatcher queue.
 *   2. Status is read back by polling the daemon's own status.json
 *      (written into this WAF's directory,
 *      /var/local/mesquite/kpod/status.json) with a plain
 *      same-directory XMLHttpRequest every 3 seconds.
 *
 * Playback: this WAF's WebKit has no HTML5 media backend, so episodes are
 * streamed by the daemon itself (mp3 decode -> the device's GStreamer
 * mixersink -> Bluetooth speaker). The WAF is a remote control.
 */

var KPOD_ID = "dev.qingshan.kpodd";
var PRESS_FLASH_MS = 300;
var PLAYLIST_PAGE_SIZE = 10;
var POSITION_PAGE_SIZE = 10;
var DETAILS_CHAPTERS_PER_PAGE = 6;
var DETAILS_NOTES_ROWS = 13;
var DETAILS_ROW_CHARS = 70;

var refreshTimer = null;

var kpodState = {
    lastData: null,
    playlistPage: 0,
    positionId: "",
    positionPage: 0,
    searchPagePickerPage: 0,
    searchPage: 0,
    searchKey: "",
    overlayKind: "",
    transcriptId: "",
    transcriptTitle: "",
    transcriptLine: 0,
    navSeq: -1,
    followTranscript: true,
    transcriptFor: "",
    transcriptRequestedId: "",
    transcriptFileId: "",
    transcriptFileLoading: "",
    transcriptFile: null,
    view: "now",
    panel: "transcript",
    compact: false,
    compactKnown: false,
    fitting: false,
    detailsId: "",
    detailsSeq: -1,
    detailsDoc: null,
    detailsPage: 0,
    detailsLoading: -1,
    chapterLabel: "",
    showArt: false,
    artSrc: ""
};

/* Lists re-render on every poll; rebuilding identical rows would reload
   their images, so unchanged markup is left alone. */
function setListHtml(el, html) {
    if (el.kpodHtml === html) { return; }
    el.kpodHtml = html;
    el.innerHTML = html;
}

/* Thumbnail URL for a status row's `art` file, or "" when art is off. */
function artSrc(name) {
    return (kpodState.showArt && name) ? "art/" + name : "";
}

function sendCmd(op) {
    if (sendJsonCmd(KPOD_ID, op)) {
        setError("");
        return true;
    }
    return false;
}

/* The `?v=` of this page's own scripts (pkg-build stamps the package version). */
function pageVersion() {
    var scripts = document.getElementsByTagName ? document.getElementsByTagName("script") : [];
    var i;
    for (i = 0; i < scripts.length; i++) {
        var m = /core\.js\?v=([^&"]+)/.exec(scripts[i].src || "");
        if (m) { return m[1]; }
    }
    return "";
}

/*
 * After an install the daemon restarts with the new version while Mesquite
 * keeps the old page in memory. Reload once per version; the query string
 * stops a loop if the files and the daemon ever disagree.
 */
function reloadIfStale(data) {
    var want = data && data.version;
    var have = pageVersion();
    if (!want || !have || want === have) { return false; }
    var marker = "reload=" + encodeURIComponent(want);
    var href = String(window.location.href || "");
    if (href.indexOf(marker) >= 0) { return false; }
    window.location.replace(href.split("?")[0].split("#")[0] + "?" + marker);
    return true;
}

function renderStatus(data) {
    if (reloadIfStale(data)) { return; }
    render(data);
}

function fetchStatusJson() {
    pollStatusJson(renderStatus, "status.json missing - is kpodd running? Tap the Home screen icon to reopen the app (it restarts the daemon).");
}

/* Page X of `el`'s left edge, summed over offsetParent (no getBoundingClientRect). */
function docLeft(el) {
    var x = 0;
    while (el) {
        x += el.offsetLeft || 0;
        el = el.offsetParent;
    }
    return x;
}

/* Page X of a mouse event. */
function eventPageX(ev) {
    if (typeof ev.pageX === "number") {
        return ev.pageX;
    }
    var scroll = (document.body && document.body.scrollLeft) || 0;
    return (ev.clientX || 0) + scroll;
}

function flashThen(el, fn) {
    if (!el) {
        fn();
        return;
    }
    var classes = " " + (el.className || "") + " ";
    var active = classes.indexOf(" active ") >= 0 || classes.indexOf(" primary ") >= 0 ||
        classes.indexOf(" selected ") >= 0;
    el.style.backgroundColor = active ? "#fff" : "#000";
    el.style.color = active ? "#000" : "#fff";
    setTimeout(function () {
        el.style.backgroundColor = "";
        el.style.color = "";
        fn();
    }, PRESS_FLASH_MS);
}

function bindTap(el, fn) {
    if (!el) {
        return;
    }
    var locked = false;
    function go(ev) {
        if (locked) {
            return;
        }
        locked = true;
        if (ev && ev.preventDefault) {
            ev.preventDefault();
        }
        flashThen(el, function () {
            locked = false;
            fn(ev);
        });
    }
    el.addEventListener("mousedown", go);
}
