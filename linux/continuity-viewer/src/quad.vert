#version 450

layout(push_constant) uniform PushConstants {
    vec4 rect; // (x_ndc, y_ndc, w_ndc, h_ndc)
} pc;

layout(location = 0) out vec2 v_uv;

void main() {
    vec2 pos = vec2(
        (gl_VertexIndex == 1 || gl_VertexIndex == 2 || gl_VertexIndex == 4) ? 1.0 : 0.0,
        (gl_VertexIndex == 2 || gl_VertexIndex == 4 || gl_VertexIndex == 5) ? 1.0 : 0.0
    );
    v_uv = pos;
    vec2 ndc = pc.rect.xy + pos * pc.rect.zw;
    gl_Position = vec4(ndc, 0.0, 1.0);
}
