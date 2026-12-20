#version 330

in vec3 v_position;
in vec3 v_normal;
in vec2 v_uv;
in vec4 v_color;

uniform vec4 u_lights[32];
uniform vec4 u_scene[4];
uniform vec4 u_material[3];
uniform sampler2D u_texture;

out vec4 o_color;

const float PI = 3.14159265;
const float EPSILON = 1e-6;

vec3 f_schlick(vec3 f0, float f90, float vh) {
	float f = exp2((-5.55473 * vh - 6.98316) * vh);
	return f0 * (1.0 - f) + f90 * f;
}

float v_ggx_smith_correlated(float alpha, float nl, float nv) {
	float a2 = alpha * alpha;
	float gv = nl * sqrt(a2 + (1.0 - a2) * nv * nv);
	float gl = nv * sqrt(a2 + (1.0 - a2) * nl * nl);
	return 0.5 / max(gv + gl, EPSILON);
}

float d_ggx(float alpha, float nh) {
	float a2 = alpha * alpha;
	float d = nh * nh * (a2 - 1.0) + 1.0;
	return a2 / (PI * d * d);
}

vec2 dfg(float roughness, float nv) {
	vec4 r = roughness * vec4(-1.0, -0.0275, -0.572, 0.022) + vec4(1.0, 0.0425, 1.04, -0.04);
	float a004 = min(r.x * r.x, exp2(-9.28 * nv)) * r.x + r.y;
	return vec2(-1.04, 1.04) * a004 + r.zw;
}

float attenuation(float distance, float range, float decay) {
	float falloff = 1.0 / max(pow(distance, decay), 0.01);
	if (range > 0.0) {
		float r = distance / range;
		float window = clamp(1.0 - r * r * r * r, 0.0, 1.0);
		falloff *= window * window;
	}
	return falloff;
}

vec3 shade(vec3 base, vec3 n, vec3 v) {
	float metal = u_material[0].w;
	float roughness = max(u_material[1].x, 0.0525);
	float alpha = roughness * roughness;
	vec3 diffuse = base * (1.0 - metal);
	vec3 f0 = mix(vec3(0.04), base, metal);
	float nv = clamp(dot(n, v), 0.0, 1.0);
	vec2 ab = dfg(roughness, nv);
	float ess = ab.x + ab.y;
	vec3 compensation = 1.0 + f0 * (1.0 / ess - 1.0);

	vec3 direct_diffuse = vec3(0.0);
	vec3 direct_specular = vec3(0.0);
	int count = int(u_scene[0].w);
	for (int i = 0; i < 8; i++) {
		if (i >= count) break;
		vec4 where = u_lights[4 * i];
		vec4 color = u_lights[4 * i + 1];
		vec4 axis = u_lights[4 * i + 2];
		vec4 cone = u_lights[4 * i + 3];
		vec3 l = where.xyz;
		float reaching = 1.0;
		if (where.w > 0.5) {
			vec3 offset = where.xyz - v_position;
			float distance = length(offset);
			l = offset / max(distance, EPSILON);
			reaching = attenuation(distance, color.w, axis.w);
			if (cone.z > 0.5) reaching *= smoothstep(cone.x, cone.y, dot(-l, axis.xyz));
		}
		vec3 irradiance = clamp(dot(n, l), 0.0, 1.0) * reaching * color.rgb;
		vec3 h = normalize(l + v);
		float nl = clamp(dot(n, l), 0.0, 1.0);
		float nh = clamp(dot(n, h), 0.0, 1.0);
		float vh = clamp(dot(v, h), 0.0, 1.0);
		vec3 specular = f_schlick(f0, 1.0, vh) * (v_ggx_smith_correlated(alpha, nl, nv) * d_ggx(alpha, nh));
		direct_specular += irradiance * specular * compensation;
		direct_diffuse += irradiance * (1.0 / PI) * diffuse * (1.0 - f_schlick(vec3(0.04), 1.0, vh));
	}

	vec3 hemisphere = mix(u_scene[1].rgb, u_scene[0].rgb, 0.5 * dot(n, u_scene[2].xyz) + 0.5);
	vec3 fss_ess = vec3(0.04) * ab.x + ab.y;
	float ems = 1.0 - ess;
	vec3 f_avg = vec3(0.04) + (1.0 - vec3(0.04)) * 0.047619;
	vec3 fms = fss_ess * f_avg / (1.0 - ems * f_avg);
	vec3 indirect_diffuse = hemisphere * (1.0 / PI) * diffuse * (1.0 - fss_ess - fms * ems);
	return direct_diffuse + indirect_diffuse + direct_specular + u_material[0].rgb;
}

vec3 aces(vec3 color, float exposure) {
	mat3 input_mat = mat3(vec3(0.59719, 0.07600, 0.02840), vec3(0.35458, 0.90834, 0.13383), vec3(0.04823, 0.01566, 0.83777));
	mat3 output_mat = mat3(vec3(1.60475, -0.10208, -0.00327), vec3(-0.53108, 1.10813, -0.07276), vec3(-0.07367, -0.00605, 1.07602));
	vec3 v = input_mat * (color * (exposure / 0.6));
	v = (v * (v + 0.0245786) - 0.000090537) / (v * (0.983729 * v + 0.4329510) + 0.238081);
	return clamp(output_mat * v, 0.0, 1.0);
}

vec3 neutral(vec3 color, float exposure) {
	color *= exposure;
	float x = min(color.r, min(color.g, color.b));
	color -= x < 0.08 ? x - 6.25 * x * x : 0.04;
	float peak = max(color.r, max(color.g, color.b));
	if (peak < 0.76) return color;
	float new_peak = 1.0 - 0.0576 / (peak - 0.52);
	color *= new_peak / peak;
	float g = 1.0 - 1.0 / (0.15 * (peak - new_peak) + 1.0);
	return mix(color, vec3(new_peak), g);
}

vec3 agx(vec3 color, float exposure) {
	mat3 inset = mat3(vec3(0.842479062253094, 0.0423282422610123, 0.0423756549057051),
		vec3(0.0784335999999992, 0.878468636469772, 0.0784336), vec3(0.0792237451477643, 0.0791661274605434, 0.879142973793104));
	mat3 outset = mat3(vec3(1.19687900512017, -0.0528968517574562, -0.0529716355144438),
		vec3(-0.0980208811401368, 1.15190312990417, -0.0980434501171241), vec3(-0.0990297440797205, -0.0989611768448433, 1.15107367264116));
	vec3 v = clamp(log2(max(inset * (color * exposure), vec3(1e-10))), -12.47393, 4.026069);
	v = (v + 12.47393) / (4.026069 + 12.47393);
	vec3 v2 = v * v;
	vec3 v4 = v2 * v2;
	v = outset * (15.5 * v4 * v2 - 40.14 * v4 * v + 31.96 * v4 - 6.868 * v2 * v + 0.4298 * v2 + 0.1191 * v - 0.00232);
	return clamp(pow(max(v, vec3(0.0)), vec3(2.2)), 0.0, 1.0);
}

vec3 tone_map(vec3 color) {
	float mode = u_scene[2].w;
	float exposure = u_scene[3].x;
	if (mode > 2.5) return agx(color, exposure);
	if (mode > 1.5) return neutral(color, exposure);
	if (mode > 0.5) return aces(color, exposure);
	return color;
}

vec3 srgb_encode(vec3 c) {
	c = clamp(c, 0.0, 1.0);
	return mix(c * 12.92, 1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, step(vec3(0.0031308), c));
}

void main() {
	vec4 base = v_color * texture(u_texture, v_uv);
	if (base.a < u_material[1].y) discard;
	vec3 color = base.rgb + u_material[0].rgb;
	if (u_material[1].z > 0.5) {
		vec3 n = normalize(v_normal);
		if (u_material[2].x > 0.5) n = -n;
		vec3 v = u_scene[1].w > 0.5 ? vec3(0.0, 0.0, 1.0) : normalize(-v_position);
		color = shade(base.rgb, n, v);
	}
	if (u_material[1].w > 0.5) color = tone_map(color);
	o_color = vec4(srgb_encode(max(color, 0.0)), u_material[2].y > 0.5 ? clamp(base.a, 0.0, 1.0) : 1.0);
}
