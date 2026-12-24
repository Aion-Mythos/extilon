#version 440
// SPDX-License-Identifier: GPL-3.0-or-later

layout(location = 0) in vec2 position;
layout(location = 1) in vec2 atlasPosition;
layout(location = 2) in vec4 color;
// 0 for shapes in one colour, 1 for pictures with their own colours.
layout(location = 3) in float colored;

layout(location = 0) out vec2 vAtlasPosition;
layout(location = 1) out vec4 vColor;
layout(location = 2) out float vColored;

layout(std140, binding = 0) uniform buf {
    mat4 matrix;
    float opacity;
};

void main() {
    vAtlasPosition = atlasPosition;
    vColor = color;
    vColored = colored;
    gl_Position = matrix * vec4(position, 0.0, 1.0);
}
