// Web Audio playback engine: decoded buffers start on the next audio frame.
const clamp = (v, min, max) => Math.min(max, Math.max(min, v));

export class AudioEngine {
  constructor() {
    this.buffers = new Map(); // trackId -> { buffer, duration }
    this.instances = new Map(); // iid -> instance
    this.seq = 0;
    this.onChange = null;

    const AC = window.AudioContext || window.webkitAudioContext;
    this.ctx = new AC({ latencyHint: 'interactive' });
    this.master = this.ctx.createGain();
    this.master.gain.value = 0.8;
    this.master.connect(this.ctx.destination);
  }

  async unlock() {
    if (this.ctx.state !== 'running') {
      try {
        await this.ctx.resume();
      } catch {
        /* needs a gesture; next click will retry */
      }
    }
  }

  hasBuffer(trackId) {
    return this.buffers.has(trackId);
  }

  duration(trackId) {
    const entry = this.buffers.get(trackId);
    return entry ? entry.duration : 0;
  }

  async load(trackId, url) {
    if (this.buffers.has(trackId)) return this.buffers.get(trackId);
    const res = await fetch(url || `/api/audio/${trackId}`);
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    const data = await res.arrayBuffer();
    const buffer = await this.ctx.decodeAudioData(data);
    const entry = { buffer, duration: buffer.duration };
    this.buffers.set(trackId, entry);
    return entry;
  }

  play({ trackId, name, scene = null, sceneKey = null, gain = 1, fadeIn = 0.01, loop = false, fadeOut = 0.5 }) {
    const entry = this.buffers.get(trackId);
    if (!entry) throw new Error('sound is not decoded yet');

    const now = this.ctx.currentTime;
    const source = this.ctx.createBufferSource();
    source.buffer = entry.buffer;
    source.loop = !!loop;

    const gainNode = this.ctx.createGain();
    const target = clamp(Number(gain) || 0, 0, 1.5);
    const fade = Math.max(0, Number(fadeIn) || 0);
    const startAt = now + 0.005;
    gainNode.gain.setValueAtTime(fade > 0 ? 0.0001 : target, now);
    if (fade > 0) gainNode.gain.linearRampToValueAtTime(target, now + fade);

    source.connect(gainNode).connect(this.master);
    source.start(startAt);

    const inst = {
      iid: ++this.seq,
      trackId,
      name: name || 'Untitled',
      scene,
      sceneKey,
      source,
      gainNode,
      gain: target,
      muted: false,
      loop: !!loop,
      startedAt: startAt,
      duration: entry.duration,
      fadeOut: Math.max(0, Number(fadeOut) || 0),
      stopped: false,
    };
    this.instances.set(inst.iid, inst);

    source.onended = () => {
      if (this.instances.get(inst.iid) === inst) {
        this.instances.delete(inst.iid);
        this.onChange?.();
      }
    };

    this.onChange?.();
    return inst;
  }

  setGain(iid, value) {
    const inst = this.instances.get(iid);
    if (!inst) return;
    inst.gain = clamp(Number(value) || 0, 0, 1.5);
    this.#applyGain(inst);
    this.onChange?.();
  }

  setMuted(iid, muted) {
    const inst = this.instances.get(iid);
    if (!inst) return;
    inst.muted = !!muted;
    this.#applyGain(inst);
    this.onChange?.();
  }

  #applyGain(inst) {
    const now = this.ctx.currentTime;
    const target = inst.muted ? 0.0001 : inst.gain;
    const param = inst.gainNode.gain;
    param.cancelScheduledValues(now);
    param.setTargetAtTime(target, now, 0.012);
  }

  stop(iid, fade = 0.05) {
    const inst = this.instances.get(iid);
    if (!inst || inst.stopped) return;
    inst.stopped = true;

    const now = this.ctx.currentTime;
    const fadeTime = Math.max(0.005, Number(fade) || 0.05);
    const param = inst.gainNode.gain;
    param.cancelScheduledValues(now);
    param.setValueAtTime(Math.max(0.0001, param.value), now);
    param.linearRampToValueAtTime(0.0001, now + fadeTime);
    try {
      inst.source.stop(now + fadeTime + 0.03);
    } catch {
      /* already ended */
    }

    this.instances.delete(iid);
    this.onChange?.();
  }

  stopAll(fade = 0.4) {
    for (const iid of [...this.instances.keys()]) this.stop(iid, fade);
  }

  stopWhere(predicate, fade = 0.1) {
    for (const inst of [...this.instances.values()]) {
      if (predicate(inst)) this.stop(inst.iid, fade);
    }
  }

  position(iid) {
    const inst = this.instances.get(iid);
    if (!inst) return 0;
    const elapsed = Math.max(0, this.ctx.currentTime - inst.startedAt);
    if (inst.loop && inst.duration > 0) return elapsed % inst.duration;
    return Math.min(elapsed, inst.duration);
  }

  setMaster(value) {
    const v = clamp(Number(value) || 0, 0, 1);
    this.master.gain.setTargetAtTime(v, this.ctx.currentTime, 0.02);
  }

  list() {
    return [...this.instances.values()];
  }

  forTrack(trackId) {
    return this.list().filter((inst) => inst.trackId === trackId);
  }
}
