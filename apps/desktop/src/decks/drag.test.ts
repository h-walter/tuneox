import { expect, test } from "bun:test";
import { fileDropPoint } from "./drag";

const mac = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15";

test("a Mac drop loses the part of the webview under the title bar", () => {
  const win = { userAgent: mac, devicePixelRatio: 2, frameHeight: 900, innerHeight: 872 };
  expect(fileDropPoint({ x: 200, y: 528 }, win)).toEqual([200, 500]);
});

test("in full screen there's no title bar to take off", () => {
  const win = { userAgent: mac, devicePixelRatio: 2, frameHeight: 900, innerHeight: 900 };
  expect(fileDropPoint({ x: 200, y: 500 }, win)).toEqual([200, 500]);
});

test("Windows sends physical pixels", () => {
  const win = { userAgent: "Mozilla/5.0 (Windows NT 10.0)", devicePixelRatio: 1.5, frameHeight: 900, innerHeight: 860 };
  expect(fileDropPoint({ x: 300, y: 600 }, win)).toEqual([200, 400]);
});
