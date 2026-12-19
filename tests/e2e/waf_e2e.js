/* Run with Node: exercises the shipped ES5 WAF without a Kindle. */
var assert = require("assert");
var fs = require("fs");
var vm = require("vm");
var markup = fs.readFileSync("kpm/waf/index.html", "utf8");
var elements = {}, timers = [], sent = [], domReady;
function makeElement(id) {
    var el = { id:id, className:"", value:"", style:{}, listeners:{}, attrs:{}, disabled:false,
        addEventListener:function (kind, fn) { this.listeners[kind] = fn; },
        getAttribute:function (name) { return this.attrs[name] || null; },
        setAttribute:function (name, value) { this.attrs[name] = value; } };
    var html = "";
    Object.defineProperty(el, "innerHTML", {
        get:function () { return html; },
        set:function (value) {
            html = String(value);
            var found, ids = /\bid="([^"]+)"/g;
            while ((found = ids.exec(html))) {
                if (!elements[found[1]]) { makeElement(found[1]); }
            }
        }
    });
    elements[id] = el;
}
markup.replace(/\bid="([^"]+)"/g, function (_, id) { makeElement(id); });
var docListeners = {};
var replaced = [];
var fakeWindow = { location:{ href:"file:///var/local/mesquite/kpod/index.html",
    replace:function (url) { replaced.push(url); this.href = url; } } };
var scriptVersion = (markup.match(/core\.js\?v=([^"]+)/) || [])[1];
var document = { getElementsByTagName:function (tag) {
    return tag === "script" ? [{ src:"core.js?v=" + scriptVersion }] : [];
}, addEventListener:function (kind, fn) {
    if (kind === "DOMContentLoaded") { domReady = fn; }
    if (!docListeners[kind]) { docListeners[kind] = []; }
    docListeners[kind].push(fn);
} };
var kindleStub = { gestures:{} };
var context = { window:fakeWindow, encodeURIComponent:encodeURIComponent, document:document, byId:function (id) { return elements[id]; }, Math:Math, Date:Date,
    setTimeout:function (fn) { timers.push(fn); return timers.length; },
    sendJsonCmd:function (_, op) { sent.push(op); return true; },
    setError:function (text) {
        elements.error.innerHTML = text || "";
        elements.error.style.display = text ? "block" : "none";
    },
    setState:function (text, cls) {
        if (!elements.state) { return; }
        elements.state.innerHTML = text;
        elements.state.className = cls;
    },
    pollStatusJson:function () {}, startAutoRefresh:function () {}, hookChromeOnGo:function () {},
    getKindle:function () { return kindleStub; },
    esc:function (text) { return String(text).replace(/&/g,"&amp;").replace(/</g,"&lt;"); } };
vm.createContext(context);
var scripts = [], match, scriptTag = /<script[^>]+src="([^"]+)"[^>]*><\/script>/g;
while ((match = scriptTag.exec(markup))) {
    if (match[1].indexOf("waf-base.js") < 0) { scripts.push(match[1].split("?")[0]); }
}
assert.deepEqual(scripts, ["core.js", "views.js", "overlay.js", "script.js"]);
assert(markup.indexOf("style.css?v=") >= 0, "stylesheet must have a cache version");
var versions = [], versionTag = /(?:style\.css|core\.js|views\.js|overlay\.js|script\.js)\?v=([0-9A-Za-z.-]+)/g;
while ((match = versionTag.exec(markup))) { versions.push(match[1]); }
assert.equal(versions.length, 5);
assert(versions.every(function (v) { return v === versions[0]; }), "all WAF assets must share a version");
var exploreMarkup = markup.slice(markup.indexOf('id="panel-explore"'), markup.indexOf('id="explore-list"'));
assert(exploreMarkup.indexOf('id="btn-feed"') < exploreMarkup.indexOf('id="f-search"'), "feed filter precedes search");
assert(exploreMarkup.indexOf('id="f-search"') < exploreMarkup.indexOf('id="ex-pager"'), "search and paging share the top row");
assert(exploreMarkup.indexOf('id="ex-pager"') < exploreMarkup.indexOf('</div>'), "paging stays inside the search row");
assert(!/btn-add-show|btn-sync-ex|ex-label/.test(exploreMarkup), "search has no show or sync toolbar");
scripts.forEach(function (name) {
    vm.runInContext(fs.readFileSync("kpm/waf/" + name, "utf8"), context, { filename:name });
});
assert(domReady, "WAF must register its startup handler");
domReady();
function flush() { while (timers.length) { timers.shift()(); } }
assert.equal(context.pageVersion(), scriptVersion);
assert.equal(context.reloadIfStale({ version:scriptVersion }), false, "same version keeps the page");
assert.equal(context.reloadIfStale({}), false, "older daemons without a version keep the page");
assert.equal(context.reloadIfStale({ version:"9.9.9-new" }), true, "a newer daemon reloads the page");
assert.equal(replaced.pop(), "file:///var/local/mesquite/kpod/index.html?reload=9.9.9-new");
assert.equal(context.reloadIfStale({ version:"9.9.9-new" }), false, "reload happens once per version");
function press(id) { elements[id].listeners.mousedown({ preventDefault:function () {} }); flush(); }
context.render({ state:"idle", playing:true, playPosition:30, currentId:"one", playlist:[{
    id:"one", title:"Episode", feed:"Feed", duration:60, downloaded:true, playable:true, current:true
}], explore:{items:[], total:0, offset:0, limit:5, feed:"", query:""}, feeds:[] });
assert(markup.indexOf('class="bar"') < markup.indexOf('id="np-time"'), "played time sits below the progress bar");
assert(markup.indexOf('id="btn-bt"') < markup.indexOf('id="error"'), "status error sits under the play controls");
assert(markup.indexOf('id="error"') < markup.indexOf('id="transcript-panel"'), "status error stays inside the player");
assert(/F04C/.test(elements["btn-play"].innerHTML), "playing state keeps an icon");
assert.equal(elements["np-time"].innerHTML, "0:30 / 1:00");
assert.equal(elements["np-meta"].innerHTML, "Feed");
assert(/Episode/.test(elements.playlist.innerHTML));
press("btn-play");
assert.equal(sent.pop().op, "play_stop", "pause icon stops active playback");
press("btn-back15");
assert.equal(sent.pop().delta, -15);
press("btn-fwd15");
assert.equal(sent.pop().delta, 15);
[["btn-m10", -600], ["btn-m5", -300], ["btn-p5", 300], ["btn-p10", 600]].forEach(function (pair) {
    elements[pair[0]].attrs["data-seek"] = String(pair[1]);
    press(pair[0]);
    var op = sent.pop();
    assert.equal(op.op, "play_seek");
    assert.equal(op.delta, pair[1], pair[0]);
});
var barHit = elements["bar-hit"];
barHit.offsetLeft = 40; barHit.offsetWidth = 400;
barHit.offsetParent = { offsetLeft:10, offsetParent:null };
barHit.listeners.mousedown({ pageX:250, preventDefault:function () {} });
var seekTo = sent.pop();
assert.equal(seekTo.op, "play_seek_to");
assert.equal(seekTo.position, 30, "tap halfway across a 60s episode");
assert.equal(elements["bar-fill"].style.width, "50%");
barHit.listeners.mousedown({ pageX:5, preventDefault:function () {} });
assert.equal(sent.pop().position, 0, "taps left of the bar clamp to the start");
barHit.listeners.mousedown({ pageX:900, preventDefault:function () {} });
assert.equal(sent.pop().position, 60, "taps right of the bar clamp to the end");
assert(/\.compact[^{]*\.bar-hit/.test(fs.readFileSync("kpm/waf/style.css", "utf8")), "compact hides the seek bar");
press("btn-bt");
assert.equal(sent.pop().op, "bt_toggle");
assert.equal(elements["btn-sync"].innerHTML, "Sync");
press("btn-sync");
assert.equal(sent.pop().op, "sync_now");
context.render({ state:"running", phase:"idle", playing:true, playPosition:30, currentId:"one", playlist:[{
    id:"one", title:"Episode", feed:"Feed", duration:60, downloaded:true, playable:true, current:true
}], explore:{items:[], total:0, offset:0, limit:5, feed:"", query:""}, feeds:[] });
assert.equal(elements["btn-sync"].innerHTML, "Sync", "playback alone is not a sync");
context.render({ state:"running", phase:"syncing", playing:true, playPosition:30, currentId:"one", playlist:[{
    id:"one", title:"Episode", feed:"Feed", duration:60, downloaded:true, playable:true, current:true
}], explore:{items:[], total:0, offset:0, limit:5, feed:"", query:""}, feeds:[] });
assert.equal(elements["btn-sync"].innerHTML, "Syncing\u2026");
press("btn-sync");
assert.equal(sent.pop().op, "sync_stop", "tapping during a sync stops it");
function fakeTarget(attrs) {
    return { attrs:attrs, style:{}, className:"", disabled:false,
        getAttribute:function (name) { return name in this.attrs ? this.attrs[name] : null; } };
}
function overlayTap(attrs) {
    elements["overlay-body"].listeners.mousedown({ target:fakeTarget(attrs) });
    flush();
}
var sleepBase = { state:"idle", playing:true, playPosition:30, currentId:"one", playlist:[{
    id:"one", title:"Episode", feed:"Feed", duration:60, downloaded:true, playable:true, current:true
}], explore:{items:[], total:0, offset:0, limit:5, feed:"", query:""}, feeds:[] };
function withSleep(sl) { var d = JSON.parse(JSON.stringify(sleepBase)); d.sleep = sl; return d; }
context.render(withSleep({ mode:"", deadline:null, minutes:0, debug:false }));
assert(/Sleep<?/.test(elements["btn-sleep"].innerHTML) && !/\dm/.test(elements["btn-sleep"].innerHTML));
assert.equal(elements["btn-sleep"].className, "sleep");
assert.equal(context.sleepLabel(withSleep({ mode:"timer", deadline:1000 + 23 * 60 - 5 }), 1000 * 1000), "Sleep 23m");
assert.equal(context.sleepLabel(withSleep({ mode:"timer", deadline:1000 }), 1000 * 1000 - 999), "Sleep 1m", "never shows 0m");
assert.equal(context.sleepLabel(withSleep({ mode:"timer", deadline:1000 }), 1000 * 1000 + 1), "Sleep", "past the deadline it is off");
var pausedTimer = withSleep({ mode:"timer", deadline:Math.floor(new Date().getTime() / 1000) + 10 * 60 });
pausedTimer.playing = false; pausedTimer.state = "idle";
assert.equal(context.sleepLabel(pausedTimer, new Date().getTime()), "Sleep 10m", "countdown shows while paused");
assert.equal(context.sleepLabel(withSleep({ mode:"episode" }), 0), "Sleep: end");
var soon = Math.floor(Date.now() / 1000) + 23 * 60;
context.render(withSleep({ mode:"timer", deadline:soon, minutes:30, debug:false }));
assert(/Sleep 23m/.test(elements["btn-sleep"].innerHTML), elements["btn-sleep"].innerHTML);
assert.equal(elements["btn-sleep"].className, "sleep on");
press("btn-sleep");
assert.equal(context.kpodState.overlayKind, "sleep");
var pickerHtml = elements["overlay-body"].innerHTML;
assert(/15 min/.test(pickerHtml) && /90 min/.test(pickerHtml) && /End of episode/.test(pickerHtml) && /Off/.test(pickerHtml));
assert(!/1 min \(test\)/.test(pickerHtml), "test option is hidden without debugSleep");
assert(!/End of chapter/.test(pickerHtml), "no chapter option without chapters");
assert(/selected" data-sleep-minutes="30"/.test(pickerHtml), "current choice is marked");
overlayTap({ "data-sleep-minutes":"45" });
var op = sent.pop();
assert.equal(op.op, "sleep_set"); assert.equal(op.minutes, 45);
assert.equal(context.kpodState.overlayKind, "", "choosing closes the picker");
context.render(withSleep({ mode:"", debug:true }));
press("btn-sleep");
assert(/1 min \(test\)/.test(elements["overlay-body"].innerHTML), "debugSleep shows the test option");
overlayTap({ "data-sleep-mode":"episode" });
op = sent.pop(); assert.equal(op.op, "sleep_set"); assert.equal(op.mode, "episode");
var withChapters = withSleep({ mode:"" }); withChapters.chapters = [{ start:0, title:"Intro" }];
context.render(withChapters);
press("btn-sleep");
assert(/End of chapter/.test(elements["overlay-body"].innerHTML));
overlayTap({ "data-sleep-mode":"off" });
assert.equal(sent.pop().op, "sleep_cancel");
assert.equal(elements["btn-bt"].className, "");
context.render({ state:"idle", playing:true, playPosition:30, currentId:"one", btConnected:true, btName:"Office speaker", playlist:[{
    id:"one", title:"Episode", feed:"Feed", duration:60, downloaded:true, playable:true, current:true
}], explore:{items:[], total:0, offset:0, limit:5, feed:"", query:""}, feeds:[] });
assert.equal(elements["btn-bt"].className, "on");
assert(/Office speaker/.test(elements["btn-bt"].title));
context.render({ state:"idle", playing:true, playPosition:30, currentId:"one", lastError:"Could not reach the speaker.", btConnected:false, playlist:[{
    id:"one", title:"Episode", feed:"Feed", duration:60, downloaded:true, playable:true, current:true
}], explore:{items:[], total:0, offset:0, limit:5, feed:"", query:""}, feeds:[] });
assert.equal(elements.error.style.display, "block");
assert(/reach the speaker/.test(elements.error.innerHTML));
assert.equal(elements["np-time"].innerHTML, "0:30 / 1:00");
context.render({ state:"idle", playing:true, playPosition:30, currentId:"one", lastError:"", playlist:[{
    id:"one", title:"Episode", feed:"Feed", duration:60, downloaded:true, playable:true, current:true
}], explore:{items:[], total:0, offset:0, limit:5, feed:"", query:""}, feeds:[] });
assert.equal(elements.error.style.display, "none");
context.render({ state:"idle", playing:false, playPosition:0, currentId:"one", playlist:[{
    id:"one", title:"Episode", feed:"Feed", duration:60, downloaded:true, playable:true, current:true, hasTranscript:true
}], explore:{items:[], total:0, offset:0, limit:5, feed:"", query:""}, feeds:[], transcript:{id:"", state:"", text:"", error:""} });
assert.equal(sent.pop().op, "transcript_open");
assert(/Loading transcript/.test(elements["transcript-body"].innerHTML));
context.render({ state:"idle", playing:true, playPosition:30, currentId:"one", playlist:[{
    id:"one", title:"Episode", feed:"Feed", duration:60, downloaded:true, playable:true, current:true, hasTranscript:false
}], explore:{items:[], total:0, offset:0, limit:5, feed:"", query:""}, feeds:[], transcriptApi:true, transcript:{id:"one", state:"loading", text:"", error:"Transcript is being prepared.", cues:[]} });
assert(/being prepared/.test(elements["transcript-body"].innerHTML));
context.render({ state:"idle", playing:true, playPosition:30, currentId:"one", playlist:[{
    id:"one", title:"Episode", feed:"Feed", duration:60, downloaded:true, playable:true, current:true, hasTranscript:false
}], explore:{items:[], total:0, offset:0, limit:5, feed:"", query:""}, feeds:[], transcriptApi:true, transcript:{id:"one", state:"ready", text:"The words are ready.", error:"", cues:[]} });
assert(/The words are ready/.test(elements["transcript-body"].innerHTML));
context.render({ state:"idle", playing:false, playPosition:0, currentId:"one", playlist:[{
    id:"one", title:"Episode", feed:"Feed", duration:60, downloaded:true, playable:true, current:true, hasTranscript:true
}], explore:{items:[], total:0, offset:0, limit:5, feed:"", query:""}, feeds:[], transcript:{id:"one", state:"ready", text:"First paragraph\nSecond paragraph", error:"", cues:[]} });
assert(/First paragraph/.test(elements["transcript-body"].innerHTML));
assert(/Second paragraph/.test(elements["transcript-body"].innerHTML));
var cues = [{ start:0, text:new Array(400).join("A") }, { start:40, text:new Array(400).join("B") }];
context.render({ state:"idle", playing:true, playPosition:45, currentId:"one", playlist:[{
    id:"one", title:"Episode", feed:"Feed", duration:60, downloaded:true, playable:true, current:true, hasTranscript:true
}], explore:{items:[], total:0, offset:0, limit:5, feed:"", query:""}, feeds:[], transcript:{id:"one", state:"ready", text:"", error:"", cues:cues} });
assert(/B/.test(elements["transcript-body"].innerHTML), "playback follows the later cue");
assert((elements["transcript-body"].innerHTML.match(/cue-now/g) || []).length > 1, "every wrapped line of the cue is highlighted");
var cueCss = fs.readFileSync("kpm/waf/style.css", "utf8").match(/\.cue-now \{[^}]*\}/);
assert(cueCss && /text-decoration:\s*underline/.test(cueCss[0]), "highlighted cue is underlined");
assert(cueCss && !/font-weight:\s*bold/.test(cueCss[0]), "highlighted cue is not bold");
docListeners.keydown[0]({ keyCode:33, target:{ tagName:"DIV" }, preventDefault:function () {} });
assert(/A/.test(elements["transcript-body"].innerHTML), "page button moves back");
assert(/Follow/.test(elements["transcript-meta"].innerHTML));
context.render({ state:"idle", playing:true, playPosition:45, currentId:"one", playlist:[{
    id:"one", title:"Episode", feed:"Feed", duration:60, downloaded:true, playable:true, current:true, hasTranscript:true
}], explore:{items:[], total:0, offset:0, limit:5, feed:"", query:""}, feeds:[], transcript:{id:"one", state:"ready", text:"", error:"", cues:cues} });
assert(/A/.test(elements["transcript-body"].innerHTML), "manual page stays until Follow");
kindleStub.gestures.onswipe("left");
assert(/B/.test(elements["transcript-body"].innerHTML), "swipe advances the transcript");
var episode = { id:"two", title:"Another", feed:"Feed", duration:90, pubDate:1700000000,
    downloaded:false, playable:true, current:false, hasTranscript:true, inPlaylist:false };
context.render({ state:"idle", playing:false, playPosition:0, currentId:"one", playlist:[episode, episode, episode, episode, episode],
    explore:{items:[episode], total:6, offset:0, limit:5, feed:"", query:"bird"}, feeds:[{title:"Feed", episodeCount:6}],
    transcript:{id:"", state:"", text:"", error:""} });
assert(/data-op="add" data-id="two"/.test(elements["explore-list"].innerHTML));
assert(/data-nav="ex-page"[^>]*>1<\/button>/.test(elements["ex-pager"].innerHTML));
assert(!/1 \/ 2/.test(elements["ex-pager"].innerHTML));
context.onListTap(action({"data-nav":"ex-page"}));
assert.equal(context.kpodState.overlayKind, "pages");
assert(/data-page-number="2"/.test(elements["overlay-body"].innerHTML));
elements["overlay-body"].listeners.mousedown({ target: action({"data-page-number":"2"}) });
flush();
assert.deepEqual(JSON.parse(JSON.stringify(sent.pop())),
    {op:"explore_query", query:"bird", feed:"", offset:5});
assert.equal(context.kpodState.overlayKind, "");
assert(/class="icon-btn" data-op="add"/.test(elements["explore-list"].innerHTML));
assert(!/class="queue-show"/.test(elements["explore-list"].innerHTML));
assert(!/class="queue-show"/.test(elements.playlist.innerHTML));
context.render({ state:"idle", playing:false, playPosition:0, currentId:"", queueMode:true,
    playlist:[episode, { id:"three", title:"Third", feed:"Other feed", playable:true, downloaded:true }],
    explore:{items:[episode], total:1, offset:0, limit:5, feed:"", query:""}, feeds:[],
    transcript:{id:"", state:"", text:"", error:""} });
assert(/data-op="position" data-id="two"[^>]*>1<\/button>/.test(elements.playlist.innerHTML));
assert(/data-nav="ex-page"[^>]*disabled>1<\/button>/.test(elements["ex-pager"].innerHTML));
assert(/data-op="position" data-id="three"[^>]*>2<\/button>/.test(elements.playlist.innerHTML));
assert(!/class="queue-show"/.test(elements.playlist.innerHTML));
context.render({ state:"idle", playing:false, playPosition:0, currentId:"", queueMode:true,
    playlist:[], queueShows:[{ id:"show", title:"Tech Brew Ride Home" }],
    explore:{items:[episode], total:8, offset:0, limit:8, feed:"show", query:""}, feeds:[],
    transcript:{id:"", state:"", text:"", error:""} });
assert(/Tech Brew\u2026/.test(elements["btn-feed"].innerHTML));
assert.equal(elements["btn-feed"].title, "Tech Brew Ride Home");
context.openFeedPicker();
assert(/class="feed-pick selected" data-feed="show"/.test(elements["overlay-body"].innerHTML));
assert(/class="feed-pick" data-feed="">All feeds/.test(elements["overlay-body"].innerHTML));
elements["overlay-body"].listeners.mousedown({ target:{ className:"feed-pick selected", style:{},
    getAttribute:function (name) { return name === "data-feed" ? "show" : null; } } });
flush();
assert.equal(sent.pop().feed, "show");
assert.equal(elements.overlay.style.display, "none");
context.render({ state:"idle", playing:false, playPosition:0, currentId:"one", playlist:[episode, episode, episode, episode, episode],
    explore:{items:[episode], total:6, offset:0, limit:5, feed:"", query:"bird"}, feeds:[{title:"Feed", episodeCount:6}],
    transcript:{id:"", state:"", text:"", error:""} });
assert(/data-op="remove" data-id="two"/.test(elements.playlist.innerHTML));
assert(/data-op="position"/.test(elements.playlist.innerHTML));
context.onListTap(action({"data-op":"position", "data-id":"two"}));
assert.equal(context.kpodState.overlayKind, "position");
assert(/Move to position/.test(elements["overlay-title"].innerHTML));
assert(/data-position="5"/.test(elements["overlay-body"].innerHTML));
elements["overlay-body"].listeners.mousedown({ target: action({"data-position":"5"}) });
flush();
var moved = sent.pop();
assert.equal(moved.op, "playlist_move");
assert.equal(moved.position, 5);
assert.equal(context.kpodState.overlayKind, "");
context.render({ state:"running", playing:true, playPosition:12, currentId:"three", queueMode:true,
    playlist:[episode, { id:"three", title:"Third", feed:"Other feed", playable:true, downloaded:true, current:true },
        { id:"four", title:"Fourth", feed:"Feed", playable:true, downloaded:true }],
    explore:{items:[], total:0, offset:0, limit:5, feed:"", query:""}, feeds:[],
    transcript:{id:"", state:"", text:"", error:""} });
assert(/class="position-btn position-current"[^>]*disabled>1<\/button>/.test(elements.playlist.innerHTML));
assert(elements.playlist.innerHTML.indexOf("Third") < elements.playlist.innerHTML.indexOf("Another"));
assert(/data-op="position" data-id="two"[^>]*>2<\/button>/.test(elements.playlist.innerHTML));
assert(/data-op="play" data-id="three"[^>]*title="Pause"/.test(elements.playlist.innerHTML));
context.onListTap(action({"data-op":"play", "data-id":"three"}));
assert.deepEqual(JSON.parse(JSON.stringify(sent.pop())), {op:"play_stop"});
context.onListTap(action({"data-op":"play", "data-id":"four"}));
assert.deepEqual(JSON.parse(JSON.stringify(sent.pop())), {op:"play_start", id:"four"});
context.onListTap(action({"data-op":"position", "data-id":"four"}));
assert(/data-position="1"[^>]*>1<\/button>/.test(elements["overlay-body"].innerHTML));
elements["overlay-body"].listeners.mousedown({ target: action({"data-position":"1"}) });
flush();
assert.deepEqual(JSON.parse(JSON.stringify(sent.pop())), {op:"play_start", id:"four"});
context.onListTap(action({"data-op":"position", "data-id":"four"}));
elements["overlay-body"].listeners.mousedown({ target: action({"data-position":"2"}) });
flush();
assert.deepEqual(JSON.parse(JSON.stringify(sent.pop())), {op:"playlist_move", id:"four", position:2});
context.render({ state:"idle", playing:false, playPosition:0, currentId:"one", playlist:[episode, episode, episode, episode, episode],
    explore:{items:[episode], total:6, offset:0, limit:5, feed:"", query:"bird"}, feeds:[{title:"Feed", episodeCount:6}],
    transcript:{id:"", state:"", text:"", error:""} });
assert(!/data-op="transcript"/.test(elements.playlist.innerHTML));
assert(!/data-op="transcript"/.test(elements["explore-list"].innerHTML));
function action(attrs) {
    return { style:{}, disabled:false, getAttribute:function (name) { return attrs[name] || null; } };
}
context.onListTap(action({"data-nav":"pl-next"}));
assert.equal(context.kpodState.playlistPage, 0);
context.onListTap(action({"data-op":"add", "data-id":"two"}));
assert.equal(sent.pop().op, "playlist_add");
context.openFeedPicker();
assert(/Feed \(6\)/.test(elements["overlay-body"].innerHTML));
assert(/class="feed-pick selected" data-feed="">All feeds/.test(elements["overlay-body"].innerHTML));
context.openFeedPicker();
assert.equal(elements.overlay.style.display, "none");
assert(context.transcriptLines(new Array(1202).join("a"), null, 0).length > 2, "long text wraps to lines");
press("btn-explore");
assert.equal(elements["panel-explore"].style.display, "");
assert.equal(elements["transcript-panel"].style.display, "none");
press("btn-explore");
assert.equal(elements["transcript-panel"].style.display, "");
press("btn-up-next");
assert.equal(elements["panel-upnext"].style.display, "");
assert(/Episode|Another/.test(elements.playlist.innerHTML));
press("btn-up-next");
var queued = [];
var q;
for (q = 0; q < 11; q++) {
    queued.push({ id:"queued-" + q, title:"Queued episode " + q, feed:"Feed", playable:true, downloaded:true });
}
context.render({ state:"idle", playing:false, playPosition:0, currentId:"", playlist:queued,
    explore:{items:[], total:0, offset:0, limit:10, feed:"", query:""}, feeds:[] });
assert.equal((elements.playlist.innerHTML.match(/class="row"/g) || []).length, 10);
assert(/1 \/ 2/.test(elements["pl-pager"].innerHTML));
context.onListTap(action({"data-nav":"pl-next"}));
assert.equal(context.kpodState.playlistPage, 1);
assert(/Queued episode 10/.test(elements.playlist.innerHTML));
assert(!/Queued episode 9/.test(elements.playlist.innerHTML));
context.render({ state:"idle", playing:false, playPosition:0, currentId:"", playlist:queued,
    explore:{items:[episode], total:225, offset:100, limit:10, feed:"show", query:"bird"}, feeds:[] });
assert(/data-nav="ex-page"[^>]*>11<\/button>/.test(elements["ex-pager"].innerHTML));
context.onListTap(action({"data-nav":"ex-page"}));
assert(/data-page-number="11"/.test(elements["overlay-body"].innerHTML));
assert(!/data-page-number="10"/.test(elements["overlay-body"].innerHTML));
elements["overlay-body"].listeners.mousedown({ target: action({"data-page-nav":"next"}) });
flush();
assert(/data-page-number="23"/.test(elements["overlay-body"].innerHTML));
elements["overlay-body"].listeners.mousedown({ target: action({"data-page-number":"23"}) });
flush();
assert.deepEqual(JSON.parse(JSON.stringify(sent.pop())),
    {op:"explore_query", query:"bird", feed:"show", offset:220});
var cached = [];
for (q = 0; q < 23; q++) {
    cached.push({id:"cached-" + q, title:"Cached episode " + q, feed:"Show", playable:true});
}
context.render({ state:"idle", playing:false, playPosition:0, currentId:"", queueMode:true, playlist:queued,
    explore:{items:cached, total:23, offset:0, limit:100, feed:"", query:""}, feeds:[] });
assert.equal((elements["explore-list"].innerHTML.match(/class="row"/g) || []).length, 10);
assert(/Cached episode 0/.test(elements["explore-list"].innerHTML));
assert(/data-nav="ex-page"[^>]*>1<\/button>/.test(elements["ex-pager"].innerHTML));
var beforeLocalPage = sent.length;
context.onListTap(action({"data-nav":"ex-page"}));
elements["overlay-body"].listeners.mousedown({ target: action({"data-page-number":"3"}) });
flush();
assert.equal(sent.length, beforeLocalPage, "cached page switch sends no command");
assert.equal((elements["explore-list"].innerHTML.match(/class="row"/g) || []).length, 3);
assert(/Cached episode 20/.test(elements["explore-list"].innerHTML));
assert(/data-nav="ex-page"[^>]*>3<\/button>/.test(elements["ex-pager"].innerHTML));
context.render({ state:"idle", playing:false, playPosition:0, currentId:"", queueMode:true, playlist:queued,
    explore:{items:cached, total:23, offset:0, limit:100, feed:"", query:""}, feeds:[] });
assert(/Cached episode 20/.test(elements["explore-list"].innerHTML), "poll keeps cached page");
context.render({ state:"idle", playing:false, playPosition:0, currentId:"", queueMode:true, playlist:queued,
    explore:{items:cached, total:23, offset:0, limit:100, feed:"", query:"new"}, feeds:[] });
assert(/Cached episode 0/.test(elements["explore-list"].innerHTML), "new query resets cached page");
context.onListTap(action({"data-op":"position", "data-id":"queued-10"}));
assert(/data-position="11"[^>]*disabled/.test(elements["overlay-body"].innerHTML));
elements["overlay-body"].listeners.mousedown({ target: action({"data-position-nav":"prev"}) });
flush();
assert(/data-position="1"/.test(elements["overlay-body"].innerHTML));
elements["overlay-body"].listeners.mousedown({ target: action({"data-position":"1"}) });
flush();
assert.equal(sent.pop().position, 1);

/* Details: row and player buttons, details.json, chapter pages and taps. */
var xhrs = [];
context.XMLHttpRequest = function () {
    var x = this; xhrs.push(x);
    x.open = function (method, url) { x.url = url; };
    x.send = function () {};
    x.respond = function (body) { x.readyState = 4; x.status = 200; x.responseText = JSON.stringify(body); x.onreadystatechange(); };
};
var detailsBase = { state:"idle", playing:true, playPosition:700, currentId:"lex", playlist:[{
    id:"lex", title:"#506 Superintelligence", feed:"Lex", duration:14000, downloaded:true, playable:true, current:true
}, { id:"other", title:"Other", feed:"Lex", duration:100, downloaded:true, playable:true, current:false }],
    explore:{items:[{ id:"ex1", title:"Explore ep", feed:"Lex", playable:true }], total:1, offset:0, limit:5, feed:"", query:""},
    feeds:[], chaptersId:"lex", chapters:[{ start:0, title:"Introduction" }, { start:146, title:"Sponsors" }, { start:635, title:"AI swarm attack" }] };
function detailsData(extra) {
    var d = JSON.parse(JSON.stringify(detailsBase));
    var k; for (k in extra) { if (extra.hasOwnProperty(k)) { d[k] = extra[k]; } }
    return d;
}
context.render(detailsData({}));
assert.equal(elements["np-chapter"].innerHTML, "AI swarm attack", "player shows the current chapter");
assert.equal(elements["np-chapter"].style.display, "");
context.render(detailsData({ playPosition:200 }));
assert.equal(elements["np-chapter"].innerHTML, "Sponsors");
context.render(detailsData({ chaptersId:"other" }));
assert.equal(elements["np-chapter"].style.display, "none", "chapters of another episode are not shown");
assert(/data-op="details" data-id="lex"/.test(elements.playlist.innerHTML), "Up next rows have Details");
assert(/data-op="details" data-id="ex1"/.test(elements["explore-list"].innerHTML), "Explore rows have Details");
assert(/\.compact \.np-chapter \{ display: none; \}/.test(fs.readFileSync("kpm/waf/style.css", "utf8")));

context.render(detailsData({}));
press("btn-details");
assert.equal(context.kpodState.overlayKind, "details");
var detailsOp = sent.pop();
assert.equal(detailsOp.op, "details_open"); assert.equal(detailsOp.id, "lex");
assert(/Loading/.test(elements["overlay-body"].innerHTML));
context.render(detailsData({ details:{ id:"lex", state:"ready", seq:4, error:"" } }));
var x = xhrs.pop();
assert.equal(x.url, "details.json?seq=4");
var chapters = [];
var i;
for (i = 0; i < 8; i++) { chapters.push({ start:i * 100, title:"Chapter " + i }); }
x.respond({ id:"lex", title:"#506 Superintelligence", feed:"Lex", pubDate:1797600000, duration:14000,
    chapters:chapters, notes:"First paragraph.\n\nSecond paragraph with a link https://lexfridman.com" });
var body = elements["overlay-body"].innerHTML;
assert(/#506 Superintelligence/.test(body) && /8 chapters/.test(body));
assert(/class="chapter-choice current" data-chapter-at="700"/.test(body), "chapter playing now is marked");
assert(/data-chapter-at="600"/.test(body) && !/data-chapter-at="500"/.test(body), "opens on the page with the current chapter");
assert(/2 \/ 3/.test(body), "two chapter pages and one notes page");
context.render(detailsData({ details:{ id:"lex", state:"ready", seq:4, error:"" } }));
assert.equal(xhrs.length, 0, "a loaded document is not fetched again");
overlayTap({ "data-details-nav":"next" });
body = elements["overlay-body"].innerHTML;
assert(/First paragraph\.<br><br>Second paragraph/.test(body), "notes keep paragraphs");
assert(/3 \/ 3/.test(body) && /data-details-nav="next" disabled/.test(body));
context.pageContent(-1);
assert(/data-chapter-at="600"/.test(elements["overlay-body"].innerHTML), "page keys turn details pages");
context.pageContent(-1);
assert(/data-chapter-at="0"/.test(elements["overlay-body"].innerHTML));
var span = { tagName:"SPAN", attrs:{}, getAttribute:function () { return null; },
    parentNode:fakeTarget({ "data-chapter-at":"146" }) };
span.parentNode.tagName = "BUTTON";
elements["overlay-body"].listeners.mousedown({ target:span }); flush();
var seek = sent.pop();
assert.equal(seek.op, "play_seek_to", "tapping a chapter of the playing episode seeks");
assert.equal(seek.position, 146);
assert.equal(context.kpodState.overlayKind, "", "a chapter tap closes Details");

context.onListTap(fakeTarget({ "data-op":"details", "data-id":"other" }));
assert.equal(sent.pop().id, "other");
context.render(detailsData({ details:{ id:"other", state:"ready", seq:5, error:"" } }));
xhrs.pop().respond({ id:"other", title:"Other", feed:"Lex", chapters:[{ start:0, title:"A" }, { start:60, title:"B" }], notes:"" });
assert(!/chapter-choice current/.test(elements["overlay-body"].innerHTML), "no current chapter for another episode");
overlayTap({ "data-chapter-at":"60" });
var start = sent.pop();
assert.equal(start.op, "play_start"); assert.equal(start.id, "other"); assert.equal(start.at, 60);

context.onListTap(fakeTarget({ "data-op":"details", "data-id":"ex1" }));
sent.pop();
context.render(detailsData({ details:{ id:"ex1", state:"error", seq:5, error:"This episode is no longer in the catalog." } }));
assert(/no longer in the catalog/.test(elements["overlay-body"].innerHTML));
context.closeOverlay();
context.onListTap(fakeTarget({ "data-op":"details", "data-id":"ex1" }));
sent.pop();
context.render(detailsData({ details:{ id:"ex1", state:"ready", seq:6, error:"" } }));
xhrs.pop().respond({ id:"ex1", title:"Explore ep", feed:"Lex", chapters:[], notes:"" });
assert(/No show notes yet/.test(elements["overlay-body"].innerHTML));
assert(!/details-pager/.test(elements["overlay-body"].innerHTML));
context.closeOverlay();

var pages = context.splitNotes("one\n\n\n\ntwo\nthree\nfour", 3, 10);
assert.deepEqual(pages, ["one\n\ntwo", "three\nfour"], "blank lines count as rows and collapse");
pages = context.splitNotes("a\nb\nLinks:\nhttp://x", 3, 20);
assert.deepEqual(pages, ["a\nb", "Links:\nhttp://x"], "a heading moves to the next page");
pages = context.splitNotes(new Array(60).join("word "), 2, 20);
assert(pages.length > 1 && pages.every(function (p) {
    return p.split("\n").length <= 2 && p.split("\n").every(function (l) { return l.length <= 40; });
}), JSON.stringify(pages));
pages = context.splitNotes("x".repeat ? "x".repeat(25) : "xxxxxxxxxxxxxxxxxxxxxxxxx", 1, 10);
assert.deepEqual(pages, ["xxxxxxxxxx", "xxxxxxxxxx", "xxxxx"], "long words are cut");
assert(/\.details-page \{ height: 15em; overflow: hidden; \}/.test(fs.readFileSync("kpm/waf/style.css", "utf8")),
    "a fixed page height keeps the pager in place");

function artData(showArt, art) {
    return { state:"idle", playing:false, playPosition:0, currentId:"one", showArt:showArt, playlist:[{
        id:"one", title:"Episode", feed:"Feed", duration:60, downloaded:true, playable:true, current:true, art:art
    }, { id:"two", title:"Other", feed:"Feed", duration:60, downloaded:true, playable:true, current:false, art:"" }],
    explore:{ items:[{ id:"ex9", title:"Explore", feed:"Feed", playable:true, art:"cafe000000000000.jpg" }],
        total:1, offset:0, limit:5, feed:"", query:"" }, feeds:[] };
}
context.render(artData(true, "0123456789abcdef.jpg"));
assert.equal(elements["np-art"].src, "art/0123456789abcdef.jpg", "player shows the current episode's art");
assert.equal(elements.player.className, "player has-art");
var rows = elements.playlist.innerHTML;
assert(/<img class="row-art" alt="" src="art\/0123456789abcdef.jpg">/.test(rows), rows);
assert(/<span class="row-art"><\/span>/.test(rows), "rows without art keep the title column aligned");
assert(/src="art\/cafe000000000000.jpg"/.test(elements["explore-list"].innerHTML), "explore rows show art");
elements.playlist.innerHTML = "stale";
context.render(artData(true, "0123456789abcdef.jpg"));
assert.equal(elements.playlist.innerHTML, "stale", "unchanged rows are not rebuilt");
context.render(artData(false, "0123456789abcdef.jpg"));
assert.equal(elements.player.className, "player", "showArt off hides the player art");
assert(!/row-art/.test(elements.playlist.innerHTML), "showArt off drops row art");
context.render(artData(true, ""));
assert.equal(elements.player.className, "player", "no stored art, no image");
var artCss = fs.readFileSync("kpm/waf/style.css", "utf8");
assert(/\.compact \.has-art \.np-art \{ display: none; \}/.test(artCss), "compact view hides the player art");
assert(/\.np-art \{ display: none;/.test(artCss), "the player image stays hidden until art arrives");
assert(markup.indexOf('id="np-art"') < markup.indexOf('id="np-title"'), "art sits left of the title");
context.render(artData(true, "0123456789abcdef.jpg"));
context.showDetailsDoc({ id:"one", title:"Episode", feed:"Feed", chapters:[], notes:"", art:"0123456789abcdef.jpg" });
assert(/<img class="details-art" alt="" src="art\/0123456789abcdef.jpg">/.test(elements["overlay-body"].innerHTML),
    "details shows the episode art");
context.closeOverlay();

context.showDetailsDoc({ id:"one", title:"Episode", feed:"Waveform", chapters:[{ start:0, title:"Intro" }, { start:140, title:"News" }],
    chaptersSource:"youtube", notes:"" });
assert(/details-approx">\u2248 Chapters from YouTube, may be a few minutes off/.test(elements["overlay-body"].innerHTML),
    "YouTube chapters are marked approximate");
context.closeOverlay();
context.showDetailsDoc({ id:"one", title:"Episode", feed:"Lex", chapters:[{ start:0, title:"Intro" }, { start:140, title:"News" }],
    chaptersSource:"file", notes:"" });
assert(!/details-approx/.test(elements["overlay-body"].innerHTML), "file chapters carry no warning");
context.closeOverlay();
context.showDetailsDoc({ id:"one", title:"Episode", feed:"Lex", chapters:[], chaptersSource:"youtube", notes:"" });
assert(!/details-approx/.test(elements["overlay-body"].innerHTML), "no chapters, no warning");
context.closeOverlay();

console.log("Kpod WAF E2E: script order, rendering, commands, paging, and overlays OK");
