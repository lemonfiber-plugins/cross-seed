// cross-seed's configuration, as lemonfiber writes it at install: it searches nothing
// until lemonfiber hands it the torrent client and the indexers, which the adapter
// beside it writes to lemonfiber.json with where cross-seed posts what it does with each
// match. What that file holds is read last, over what is set here.
"use strict";
const fs = require("node:fs");
const path = require("node:path");
const handed = path.join(__dirname, "lemonfiber.json");
module.exports = {
	apiKey: "{{secret:upstream-key}}",
	torznab: [],
	torrentClients: [],
	useClientTorrents: false,
	dataDirs: ["/data"],
	linkDirs: [],
	action: "save",
	outputDir: "/config/output",
	searchCadence: "1 day",
	rssCadence: null,
	excludeOlder: "2 weeks",
	excludeRecentSearch: "3 days",
	blockList: [],
	notificationWebhookUrls: [],
	...(fs.existsSync(handed) ? JSON.parse(fs.readFileSync(handed, "utf8")) : {}),
};
