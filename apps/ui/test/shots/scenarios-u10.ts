// Shot scenarios of U10: reading a QR code in Send, from an image (chosen,
// pasted, dropped) or from the camera (denied, or on, with a stand-in
// stream). Built on the answers of "send-review" of scenarios.ts, read when
// asked (a getter), not at load: that file loads this one.

import type { Page } from "playwright";
import { png, qrPng } from "../u10-qr-png";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";
import { scenariosU11 } from "./scenarios-u11";

const INVOICE = "lnbc200u1pjk3x5ypp5qqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqypqdq5xysxxatsyp3k7enxv4jsxqzjccqpjrzjq0ql5yr2kd3tx0nd4";
// Made when a script runs, in Node: the page that bundles this file has no Buffer.
const qr = () => Buffer.from(qrPng(INVOICE, 4));
const blank = () => Buffer.from(png(new Uint8Array(64 * 64).fill(255), 64, 64));

function over(script: (page: Page) => Promise<void>): Scenario {
  return {
    get state() {
      return scenarios["send-review"]!.state;
    },
    get answers() {
      return scenarios["send-review"]!.answers;
    },
    script,
  };
}

const toScan = async (page: Page) => {
  await page.getByTestId("to-send").click();
  await page.getByTestId("send").waitFor();
  await page.getByTestId("scan").click();
  await page.getByTestId("scan-image").waitFor();
};

/** The camera refused, as a browser that was told no. */
const refused = (page: Page) =>
  page.evaluate(() => {
    navigator.mediaDevices.getUserMedia = () => Promise.reject(new DOMException("Permission denied", "NotAllowedError"));
  });

/** A camera that is a canvas drawn on, with a zoom and a light to offer. */
const standIn = (page: Page) =>
  page.evaluate(() => {
    const canvas = document.createElement("canvas");
    canvas.width = 1280;
    canvas.height = 720;
    const context = canvas.getContext("2d")!;
    const draw = () => {
      const fill = context.createLinearGradient(0, 0, 1280, 720);
      fill.addColorStop(0, "#456");
      fill.addColorStop(1, "#ba8");
      context.fillStyle = fill;
      context.fillRect(0, 0, 1280, 720);
      requestAnimationFrame(draw);
    };
    draw();
    navigator.mediaDevices.getUserMedia = async () => {
      const stream = canvas.captureStream(15);
      const track = stream.getVideoTracks()[0]!;
      track.getCapabilities = () => ({ zoom: { min: 1, max: 4, step: 0.1 }, torch: true }) as MediaTrackCapabilities;
      return stream;
    };
  });

/** An image of `bytes` put in a clipboard or a drag, and `type` fired on the field. */
const onField = (type: "paste" | "drop" | "dragover", bytes: Buffer) => (page: Page) =>
  page.getByTestId("pay-to").evaluate(
    (field, [kind, data]) => {
      const transfer = new DataTransfer();
      transfer.items.add(new File([new Uint8Array(data as number[])], "qr.png", { type: "image/png" }));
      const event =
        kind === "paste"
          ? new ClipboardEvent("paste", { clipboardData: transfer, bubbles: true, cancelable: true })
          : new DragEvent(kind as string, { dataTransfer: transfer, bubbles: true, cancelable: true });
      field.dispatchEvent(event);
    },
    [type, [...bytes]] as const,
  );

export const scenariosU10: Record<string, Scenario> = {
  // The sheet: the camera to ask for, an image to choose.
  "send-scan-sheet": over(toScan),
  "send-scan-no-code": over(async (page) => {
    await toScan(page);
    await page.getByTestId("scan-image-input").setInputFiles({ name: "blank.png", mimeType: "image/png", buffer: blank() });
    await page.getByTestId("scan-problem").waitFor();
  }),
  "send-scan-denied": over(async (page) => {
    await refused(page);
    await toScan(page);
    await page.getByTestId("scan-camera").click();
    await page.getByTestId("scan-note").waitFor();
  }),
  "send-scan-camera": over(async (page) => {
    await standIn(page);
    await toScan(page);
    await page.getByTestId("scan-camera").click();
    await page.getByTestId("scan-light").waitFor();
    await page.waitForTimeout(300);
  }),
  // A code read: Send goes on as it does with the text pasted.
  "send-scan-image": over(async (page) => {
    await toScan(page);
    await page.getByTestId("scan-image-input").setInputFiles({ name: "qr.png", mimeType: "image/png", buffer: qr() });
    await page.getByTestId("send-review").waitFor();
  }),
  "send-paste-image": over(async (page) => {
    await page.getByTestId("to-send").click();
    await onField("paste", qr())(page);
    await page.getByTestId("send-review").waitFor();
  }),
  "send-drop-hover": over(async (page) => {
    await page.getByTestId("to-send").click();
    await onField("dragover", qr())(page);
    await page.waitForTimeout(100);
  }),
  "send-drop-image": over(async (page) => {
    await page.getByTestId("to-send").click();
    await onField("drop", qr())(page);
    await page.getByTestId("send-review").waitFor();
  }),
  "send-drop-no-code": over(async (page) => {
    await page.getByTestId("to-send").click();
    await onField("drop", blank())(page);
    await page.getByTestId("problem").waitFor();
  }),
};
Object.assign(scenariosU10, scenariosU11);
