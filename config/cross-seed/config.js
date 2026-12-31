// cross-seed's configuration, as lemonfiber writes it at install: it searches nothing
// until lemonfiber hands it the torrent client and the indexers, which the adapter
// beside it writes to lemonfiber.json with where cross-seed posts what it does with each
// match. What that file holds is read last, over what is set here.
// The daemon leaves the digest of what it read in lemonfiber.read, by which the adapter
// knows what it runs with.
"use strict";
const fs = require("node:fs");
const path = require("node:path");
const { createHash } = require("node:crypto");
const handed = path.join(__dirname, "lemonfiber.json");
const told = fs.existsSync(handed) ? fs.readFileSync(handed, "utf8") : "";
if (process.argv.includes("daemon")) {
	fs.writeFileSync(
		path.join(__dirname, "lemonfiber.read"),
		createHash("sha256").update(told).digest("hex"),
		{ mode: 0o600 },
	);
}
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
	...(told ? JSON.parse(told) : {}),
};
