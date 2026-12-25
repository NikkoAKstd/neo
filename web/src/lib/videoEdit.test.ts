import { describe, expect, it } from "vitest";
import { NO_JOB, atempoChain, changes, copies, moveBound, planAudio, planEdit, planGif, videoExt, type VideoJob } from "./videoEdit";

const job = (o: Partial<VideoJob> = {}): VideoJob => ({ ext: "mp4", start: 0, end: 20, duration: 20, ...NO_JOB, ...o });

describe("videoEdit", () => {
  it("a plain trim copies the streams", () => {
    const p = planEdit(job({ start: 2, end: 8 }));
    expect(p.args).toEqual(["-ss", "2", "-t", "6", "-i", "in.mp4", "-c:v", "copy", "-c:a", "copy", "-avoid_negative_ts", "make_zero", "-movflags", "+faststart", "out.mp4"]);
    expect(p.outSeconds).toBe(6);
  });
  it("no change at all is not a change", () => {
    expect(changes(job())).toBe(false);
    expect(changes(job({ start: 1 }))).toBe(true);
    expect(changes(job({ mute: true }))).toBe(true);
  });
  it("speed changes both video and audio and the output length", () => {
    const p = planEdit(job({ speed: 2 }));
    expect(p.args).toContain("setpts=PTS/2");
    expect(p.args.join(" ")).toContain("-af atempo=2");
    expect(p.outSeconds).toBe(10);
  });
  it("the extract is counted in seconds of the original, whatever the speed", () => {
    const p = planEdit(job({ start: 2, end: 8, speed: 2 }));
    expect(p.args.indexOf("-t")).toBeLessThan(p.args.indexOf("-i"));
    expect(p.args[p.args.indexOf("-t") + 1]).toBe("6");
    expect(p.outSeconds).toBe(3);
  });
  it("a frame-exact cut re-encodes, but only when there is a cut", () => {
    expect(copies(job({ precise: true, start: 2 }))).toBe(false);
    expect(copies(job({ precise: false, start: 2 }))).toBe(true);
    expect(copies(job({ precise: true, mute: true }))).toBe(true);
    expect(changes(job({ precise: true }))).toBe(false);
  });
  it("moving one end past the other frees the other", () => {
    expect(moveBound([2, 8], "start", 4, 20)).toEqual([4, 8]);
    expect(moveBound([2, 8], "start", 12, 20)).toEqual([12, 20]);
    expect(moveBound([5, 8], "end", 3, 20)).toEqual([0, 3]);
    expect(moveBound([0, 20], "start", 50, 20)).toEqual([19.8, 20]);
    expect(moveBound([0, 20], "end", 0, 20)).toEqual([0, 0.2]);
  });
  it("mute drops audio, volume re-encodes it", () => {
    expect(planEdit(job({ mute: true })).args).toContain("-an");
    const v = planEdit(job({ volume: 150 }));
    expect(v.args.join(" ")).toContain("-af volume=1.5");
    expect(v.args).toContain("-c:v");
    expect(v.args[v.args.indexOf("-c:v") + 1]).toBe("copy");
  });
  it("a filter and a scale go into one -vf and force a re-encode", () => {
    const p = planEdit(job({ filter: "grayscale", maxHeight: 720 }));
    const vf = p.args[p.args.indexOf("-vf") + 1]!;
    expect(vf).toBe("hue=s=0,scale=-2:'min(ih,720)'");
    expect(p.args).toContain("libx264");
  });
  it("a target size gives a video bitrate that leaves room for the audio", () => {
    const p = planEdit(job({ targetMb: 10 }));
    const k = Number(/(\d+)k/.exec(p.args[p.args.indexOf("-b:v") + 1]!)![1]);
    expect(k).toBe(Math.floor((10 * 8192) / 20 - 96));
    expect(p.args).not.toContain("-crf");
  });
  it("webm uses vp8 and opus", () => {
    const p = planEdit(job({ ext: "webm", filter: "sepia" }));
    expect(p.args).toContain("libvpx");
    expect(p.args).toContain("libopus");
    expect(p.outputName).toBe("out.webm");
    expect(p.args).not.toContain("-movflags");
  });
  it("atempo chains stay within 0.5..2", () => {
    expect(atempoChain(1)).toEqual([]);
    expect(atempoChain(4)).toEqual(["atempo=2", "atempo=2"]);
    expect(atempoChain(0.25)).toEqual(["atempo=0.5", "atempo=0.5"]);
    expect(atempoChain(1.5)).toEqual(["atempo=1.5"]);
    expect(atempoChain(3)).toEqual(["atempo=2", "atempo=1.5"]);
  });
  it("gif and audio plans", () => {
    const g = planGif(job({ start: 1, end: 4 }));
    expect(g.outputName).toBe("out.gif");
    expect(g.args.join(" ")).toContain("palettegen");
    expect(g.args).toContain("-an");
    const a = planAudio(job({ speed: 2 }));
    expect(a.args).toContain("-vn");
    expect(a.args.join(" ")).toContain("libmp3lame");
    expect(a.outputName).toBe("out.mp3");
  });
  it("videoExt", () => {
    expect(videoExt("/w/a.MP4")).toBe("mp4");
    expect(videoExt("/w/a.webm")).toBe("webm");
    expect(videoExt("/w/a.mov")).toBeNull();
  });
});
