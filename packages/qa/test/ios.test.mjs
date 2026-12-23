import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { crc32, deflateSync } from 'node:zlib';
import { findIosDevice, iosDeviceReadiness, parseIosDevices, selectOneIosDevice } from '../dist/ios-device.js';
import { checkScreenshotEvidence } from '../dist/screenshot-evidence.js';

const phone = (tunnelState, ddi = true) => ({ identifier: 'A', deviceProperties: { name: 'Phone', ddiServicesAvailable: ddi }, connectionProperties: { tunnelState } });

test('readiness follows the tunnel and developer disk image state', () => {
  assert.equal(iosDeviceReadiness(phone('connected')).ready, true);
  assert.equal(iosDeviceReadiness(phone('unavailable')).ready, false);
  assert.equal(iosDeviceReadiness(phone('connected', false)).ready, false);
  const devices = parseIosDevices(JSON.stringify({ result: { devices: [phone('connected'), { name: 'My Mac' }] } }));
  assert.equal(devices.length, 1);
  assert.equal(findIosDevice(devices, 'Phone'), devices[0]);
  assert.equal(selectOneIosDevice(devices), 'A');
  assert.equal(selectOneIosDevice([phone('disconnected')]), 'not-ready');
  assert.equal(selectOneIosDevice([phone('connected'), { ...phone('connected'), identifier: 'B' }]), 'multiple');
});

function png(width, height, pixel) {
  const chunk = (type, body) => {
    const head = Buffer.alloc(4);
    head.writeUInt32BE(body.length);
    const data = Buffer.concat([Buffer.from(type), body]);
    const tail = Buffer.alloc(4);
    tail.writeUInt32BE(crc32(data));
    return Buffer.concat([head, data, tail]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8;
  ihdr[9] = 2;
  const raw = Buffer.alloc(height * (width * 3 + 1));
  for (let y = 0; y < height; y++) for (let x = 0; x < width; x++) raw.fill(pixel(x, y), y * (width * 3 + 1) + 1 + x * 3, y * (width * 3 + 1) + 4 + x * 3);
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', ihdr), chunk('IDAT', deflateSync(raw)), chunk('IEND', Buffer.alloc(0))]);
}

test('evidence needs every state, matching sizes, no overlay and fresh captures', () => {
  const cwd = mkdtempSync(path.join(os.tmpdir(), 'rightkit-evidence-'));
  writeFileSync(path.join(cwd, 'ok.png'), png(10, 100, () => 255));
  writeFileSync(path.join(cwd, 'overlay.png'), png(10, 100, (_, y) => (y < 8 ? 0 : 255)));
  const item = (file) => ({ screenshots: [{ state: 'home', path: file, width: 10, height: 100, timestamp: 1000 }] });
  const check = (evidence, extra = {}) => checkScreenshotEvidence(evidence, { requiredStates: ['home'], cwd, ...extra });
  assert.equal(check(item('ok.png')).passes, true);
  assert.match(check(item('overlay.png')).problems[0], /system overlay/);
  assert.match(check(item('gone.png')).problems[0], /not a readable PNG/);
  assert.match(check(item('ok.png'), { requiredStates: ['home', 'settings'] }).problems[0], /settings/);
  assert.match(check(item('ok.png'), { maxAgeMinutes: 1, now: 2000 }).problems[0], /older than/);
  assert.match(check({}).problems[0], /no screenshots list/);
});
