// Paints decoded VideoFrames. Plain 2D canvas when no sharpening is wanted (cheapest,
// works without a GPU); WebGL2 with an unsharp-mask shader when sharpness > 0.

const VERT = `#version 300 es
in vec2 p;
out vec2 uv;
void main() {
  uv = vec2(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
  gl_Position = vec4(p, 0.0, 1.0);
}`;

// 5-tap unsharp mask: original + amount * (original - blur)
const FRAG = `#version 300 es
precision mediump float;
uniform sampler2D tex;
uniform vec2 texel;
uniform float amount;
in vec2 uv;
out vec4 color;
void main() {
  vec3 c = texture(tex, uv).rgb;
  vec3 blur = (texture(tex, uv + vec2(texel.x, 0.0)).rgb + texture(tex, uv - vec2(texel.x, 0.0)).rgb +
               texture(tex, uv + vec2(0.0, texel.y)).rgb + texture(tex, uv - vec2(0.0, texel.y)).rgb) * 0.25;
  color = vec4(clamp(c + amount * (c - blur), 0.0, 1.0), 1.0);
}`;

export interface Renderer {
  draw(frame: VideoFrame, sharpness: number): void;
  dispose(): void;
}

export function create2d(canvas: HTMLCanvasElement): Renderer | null {
  const ctx = canvas.getContext("2d", { alpha: false, desynchronized: true });
  if (!ctx) return null;
  return {
    draw(frame) {
      resize(canvas, frame);
      ctx.drawImage(frame, 0, 0, canvas.width, canvas.height);
    },
    dispose() {},
  };
}

export function createGl(canvas: HTMLCanvasElement): Renderer | null {
  const gl = canvas.getContext("webgl2", { alpha: false, desynchronized: true, antialias: false });
  if (!gl) return null;
  const prog = link(gl);
  if (!prog) return null;
  gl.useProgram(prog);
  const buf = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, buf);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
  const loc = gl.getAttribLocation(prog, "p");
  gl.enableVertexAttribArray(loc);
  gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
  const tex = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  const uTexel = gl.getUniformLocation(prog, "texel");
  const uAmount = gl.getUniformLocation(prog, "amount");
  return {
    draw(frame, sharpness) {
      resize(canvas, frame);
      gl.viewport(0, 0, canvas.width, canvas.height);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, frame);
      gl.uniform2f(uTexel, 1 / canvas.width, 1 / canvas.height);
      gl.uniform1f(uAmount, sharpness);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    },
    dispose() {
      gl.deleteTexture(tex);
      gl.deleteBuffer(buf);
      gl.deleteProgram(prog);
    },
  };
}

function resize(canvas: HTMLCanvasElement, frame: VideoFrame) {
  if (canvas.width !== frame.displayWidth || canvas.height !== frame.displayHeight) {
    canvas.width = frame.displayWidth;
    canvas.height = frame.displayHeight;
  }
}

function link(gl: WebGL2RenderingContext): WebGLProgram | null {
  const prog = gl.createProgram();
  for (const [type, src] of [
    [gl.VERTEX_SHADER, VERT],
    [gl.FRAGMENT_SHADER, FRAG],
  ] as const) {
    const sh = gl.createShader(type);
    if (!sh) return null;
    gl.shaderSource(sh, src);
    gl.compileShader(sh);
    if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) return null;
    gl.attachShader(prog, sh);
  }
  gl.linkProgram(prog);
  return gl.getProgramParameter(prog, gl.LINK_STATUS) ? prog : null;
}
