#version 330

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec3 a_normal;
layout(location = 2) in vec2 a_uv;
layout(location = 3) in vec4 a_color;

uniform mat4 u_projection;
uniform vec4 u_draw[9];

out vec3 v_position;
out vec3 v_normal;
out vec2 v_uv;
out vec4 v_color;

vec3 srgb_decode(vec3 c) {
	return mix(c / 12.92, pow((c + 0.055) / 1.055, vec3(2.4)), step(vec3(0.04045), c));
}

void main() {
	vec4 position = mat4(u_draw[0], u_draw[1], u_draw[2], u_draw[3]) * vec4(a_position, 1.0);
	v_position = position.xyz;
	v_normal = mat3(u_draw[4].xyz, u_draw[5].xyz, u_draw[6].xyz) * a_normal;
	v_uv = a_uv * u_draw[8].xy;
	v_color = u_draw[7] * mix(vec4(1.0), vec4(srgb_decode(a_color.rgb), a_color.a), u_draw[8].z);
	gl_Position = u_projection * position;
}
