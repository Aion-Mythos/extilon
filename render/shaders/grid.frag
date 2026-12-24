#version 440
// SPDX-License-Identifier: GPL-3.0-or-later

layout(location = 0) in vec2 vAtlasPosition;
layout(location = 1) in vec4 vColor;
layout(location = 2) in float vColored;

layout(location = 0) out vec4 fragColor;

layout(std140, binding = 0) uniform buf {
    mat4 matrix;
    float opacity;
};
layout(binding = 1) uniform sampler2D atlas;

void main() {
    vec4 texel = texture(atlas, vAtlasPosition);
    // Qt expects premultiplied alpha.
    vec4 shape = vec4(vColor.rgb, 1.0) * vColor.a * texel.a;
    fragColor = mix(shape, texel * vColor.a, vColored) * opacity;
}
