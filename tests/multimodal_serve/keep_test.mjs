// Changing a stored result (amend in tools/multimodal/ui/app.js), against a store that does with pictures what WebKit's does.
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";

const app = readFileSync(new URL("../../tools/multimodal/ui/app.js", import.meta.url), "utf8");

// A picture read from a record lives in that record's file: writing the record again takes the file away, and a
// picture that was written back as it was read is then lost in the store too.
const fileOf = blob => ({type: blob.type, gone: false, async arrayBuffer() {
  if (this.gone || blob.gone) throw Error("NotFoundError");
  return blob.arrayBuffer();
}});
const pictures = record => [record?.thumb, ...Object.values(record?.refs ?? {}).flat().map(ref => ref.blob)].filter(Boolean);
const stored = (record, change) => ({...record, ...record.thumb && {thumb: change(record.thumb)},
  ...record.refs && {refs: Object.fromEntries(Object.entries(record.refs).map(([role, list]) => [role, list.map(ref => ({...ref, blob: change(ref.blob)}))]))}});
const db = new Map(), notes = [];
const takes = {
  get(id) {
    const request = {};
    queueMicrotask(() => request.onsuccess({target: {result: db.has(id) ? stored(db.get(id), blob => blob) : undefined}}));
    return request;
  },
  put(record) {
    const next = stored(record, fileOf);
    for (const file of pictures(db.get(record.id))) file.gone = true;
    db.set(record.id, next);
  },
};
const records = async (mode, work) => { work(takes); await new Promise(setImmediate); };
const amend = new Function("records", "note", app.slice(app.indexOf("async function erase("), app.indexOf("async function keep(")) + "return amend")(records, text => notes.push(text));

const bytes = async blob => (await blob.arrayBuffer()).byteLength;
db.set(1, stored({id: 1, star: false, thumb: new Blob(["thumb"], {type: "image/webp"}), refs: {image: [{name: "a.png", blob: new Blob(["reference"])}]}}, fileOf));
const take = stored(db.get(1), blob => blob); // what a page holds after a visit

// Favourite, and not, before the first is written.
amend(take, {star: true});
await amend(take, {star: false});
assert.deepEqual(notes, []);
assert.equal(db.get(1).star, false);
for (const record of [take, db.get(1)]) assert.deepEqual(await Promise.all(pictures(record).map(bytes)), [5, 9]);
assert.equal(take.thumb.type, "image/webp");

// A result with no pictures, and one that is gone.
db.set(2, {id: 2, text: "old"});
await amend({id: 2}, {text: "new"});
assert.deepEqual(db.get(2), {id: 2, text: "new"});
await amend({id: 3}, {star: true});
assert.deepEqual(notes, ["This result is no longer stored in the browser."]);
console.log("PASS a changed result keeps its pictures, in the store and on screen");
