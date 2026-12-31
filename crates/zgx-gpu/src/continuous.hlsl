struct Vertex {
    float4 rect : LOC0;
    float4 uv : LOC1;
    float4 color : LOC2;
    float4 fade : LOC3;
    float4 options : LOC4;
    float4 shape : LOC5;
    float4 border : LOC6;
    float4 mask : LOC7;
};

struct Out {
    float4 position : SV_Position;
    float2 uv : LOC0;
    nointerpolation float4 color : LOC1;
    float2 point_ : LOC2;
    nointerpolation float4 fade : LOC3;
    nointerpolation float4 options : LOC4;
    nointerpolation float4 shape : LOC5;
    nointerpolation float4 border : LOC6;
    nointerpolation float4 mask : LOC7;
};

struct Region {
    float4 round0_;
    float4 radii0_;
    float4 round1_;
    float4 radii1_;
    float4 fade_box;
    float4 fade;
    float4 color0_;
    float4 color1_;
    float4 color2_;
    float4 tint;
};

struct Both {
    float4 retained : SV_Target0;
    float4 drawable : SV_Target1;
};

struct Basic {
    float4 position : SV_Position;
    float2 uv : LOC0;
    nointerpolation float4 color : LOC1;
    nointerpolation float texture_ : LOC2;
    nointerpolation float firmness : LOC3;
};

cbuffer viewport : register(b0) { float4 viewport; }
Texture2D<float4> atlas : register(t0);
ByteAddressBuffer regions : register(t1);
SamplerState tex_sampler : register(s0);

struct VertexOutput_vs {
    float2 uv_1 : LOC0;
    nointerpolation float4 color_2 : LOC1;
    float2 point_ : LOC2;
    nointerpolation float4 fade : LOC3;
    nointerpolation float4 options_1 : LOC4;
    nointerpolation float4 shape : LOC5;
    nointerpolation float4 border : LOC6;
    nointerpolation float4 mask : LOC7;
    float4 position_2 : SV_Position;
};

struct FragmentInput_fs {
    float2 uv_2 : LOC0;
    nointerpolation float4 color_3 : LOC1;
    float2 point_1 : LOC2;
    nointerpolation float4 fade_1 : LOC3;
    nointerpolation float4 options_2 : LOC4;
    nointerpolation float4 shape_1 : LOC5;
    nointerpolation float4 border_1 : LOC6;
    nointerpolation float4 mask_1 : LOC7;
    float4 position_3 : SV_Position;
};

struct FragmentInput_fs_plain {
    float2 uv_3 : LOC0;
    nointerpolation float4 color_4 : LOC1;
    float2 point_2 : LOC2;
    nointerpolation float4 fade_2 : LOC3;
    nointerpolation float4 options_3 : LOC4;
    nointerpolation float4 shape_2 : LOC5;
    nointerpolation float4 border_2 : LOC6;
    nointerpolation float4 mask_2 : LOC7;
    float4 position_4 : SV_Position;
};

struct FragmentInput_fs_both {
    float2 uv_4 : LOC0;
    nointerpolation float4 color_5 : LOC1;
    float2 point_3 : LOC2;
    nointerpolation float4 fade_3 : LOC3;
    nointerpolation float4 options_4 : LOC4;
    nointerpolation float4 shape_3 : LOC5;
    nointerpolation float4 border_3 : LOC6;
    nointerpolation float4 mask_3 : LOC7;
    float4 position_5 : SV_Position;
};

struct VertexOutput_vs_basic {
    float2 uv_5 : LOC0;
    nointerpolation float4 color_6 : LOC1;
    nointerpolation float texture_ : LOC2;
    nointerpolation float firmness_1 : LOC3;
    float4 position_6 : SV_Position;
};

struct FragmentInput_fs_basic {
    float2 uv_6 : LOC0;
    nointerpolation float4 color_7 : LOC1;
    nointerpolation float texture_1 : LOC2;
    nointerpolation float firmness_2 : LOC3;
    float4 position_7 : SV_Position;
};

struct FragmentInput_fs_basic_both {
    float2 uv_7 : LOC0;
    nointerpolation float4 color_8 : LOC1;
    nointerpolation float texture_2 : LOC2;
    nointerpolation float firmness_3 : LOC3;
    float4 position_8 : SV_Position;
};

float firmness(float options_y, float3 text)
{
    bool local_1 = (bool)0;

    if (!((options_y < 1.1))) {
        local_1 = (options_y > 1.5);
    } else {
        local_1 = true;
    }
    bool _e10 = local_1;
    if (_e10) {
        return 0.0;
    }
    return saturate((dot(text, float3(0.2126, 0.7152, 0.0722)) * 2.0));
}

float firm(float a, float k)
{
    return (a + (((k * 0.67) * a) * (1.0 - a)));
}

float2 ZeroValuefloat2() {
    return (float2)0;
}

float rounded(float4 b, float4 r, float feather, float2 p_1)
{
    if ((b.z < 0.0)) {
        return 1.0;
    }
    float2 half_1 = (b.zw * 0.5);
    float2 q = ((p_1 - b.xy) - half_1);
    float radius_1 = ((q.y < 0.0) ? ((q.x > 0.0) ? r.y : r.x) : ((q.x > 0.0) ? r.z : r.w));
    float2 d_1 = ((abs(q) - half_1) + (radius_1).xx);
    float sdf = ((length(max(d_1, ZeroValuefloat2())) + min(max(d_1.x, d_1.y), 0.0)) - radius_1);
    if ((feather > 0.0)) {
        float t_1 = saturate((-(sdf) / feather));
        return ((t_1 * t_1) * (3.0 - (2.0 * t_1)));
    }
    float _e58 = viewport.z;
    return saturate((0.5 - (sdf * _e58)));
}

uint naga_f2u32(float value) {
    return uint(clamp(value, 0.0, 4294967000.0));
}

Region ConstructRegion(float4 arg0, float4 arg1, float4 arg2, float4 arg3, float4 arg4, float4 arg5, float4 arg6, float4 arg7, float4 arg8, float4 arg9) {
    Region ret = (Region)0;
    ret.round0_ = arg0;
    ret.radii0_ = arg1;
    ret.round1_ = arg2;
    ret.radii1_ = arg3;
    ret.fade_box = arg4;
    ret.fade = arg5;
    ret.color0_ = arg6;
    ret.color1_ = arg7;
    ret.color2_ = arg8;
    ret.tint = arg9;
    return ret;
}

float4 tinted(float index, float4 premultiplied)
{
    bool local_2 = (bool)0;

    if ((index < 0.5)) {
        return premultiplied;
    }
    Region g = ConstructRegion(asfloat(regions.Load4((naga_f2u32(index) - 1u)*160+0)), asfloat(regions.Load4((naga_f2u32(index) - 1u)*160+16)), asfloat(regions.Load4((naga_f2u32(index) - 1u)*160+32)), asfloat(regions.Load4((naga_f2u32(index) - 1u)*160+48)), asfloat(regions.Load4((naga_f2u32(index) - 1u)*160+64)), asfloat(regions.Load4((naga_f2u32(index) - 1u)*160+80)), asfloat(regions.Load4((naga_f2u32(index) - 1u)*160+96)), asfloat(regions.Load4((naga_f2u32(index) - 1u)*160+112)), asfloat(regions.Load4((naga_f2u32(index) - 1u)*160+128)), asfloat(regions.Load4((naga_f2u32(index) - 1u)*160+144)));
    if (!((g.tint.x < 0.5))) {
        local_2 = (premultiplied.w <= 0.0);
    } else {
        local_2 = true;
    }
    bool _e21 = local_2;
    if (_e21) {
        return premultiplied;
    }
    float4 c_1 = float4((premultiplied.xyz / (premultiplied.w).xxx), 1.0);
    float3 rgb_1 = saturate(float3(dot(g.color0_, c_1), dot(g.color1_, c_1), dot(g.color2_, c_1)));
    return float4((rgb_1 * premultiplied.w), premultiplied.w);
}

float4 ZeroValuefloat4() {
    return (float4)0;
}

float faded(float4 b_1, float4 f, float2 p_2)
{
    float4 t_2 = saturate((float4((p_2.y - b_1.y), (b_1.z - p_2.x), (b_1.w - p_2.y), (p_2.x - b_1.x)) / f));
    float4 k_2 = ((f > ZeroValuefloat4()) ? ((t_2 * t_2) * ((3.0).xxxx - (2.0 * t_2))) : (1.0).xxxx);
    return (((k_2.x * k_2.y) * k_2.z) * k_2.w);
}

float region(float index_1, float2 position_1)
{
    float k_1 = (float)0;

    Region g_1 = ConstructRegion(asfloat(regions.Load4((naga_f2u32(index_1) - 1u)*160+0)), asfloat(regions.Load4((naga_f2u32(index_1) - 1u)*160+16)), asfloat(regions.Load4((naga_f2u32(index_1) - 1u)*160+32)), asfloat(regions.Load4((naga_f2u32(index_1) - 1u)*160+48)), asfloat(regions.Load4((naga_f2u32(index_1) - 1u)*160+64)), asfloat(regions.Load4((naga_f2u32(index_1) - 1u)*160+80)), asfloat(regions.Load4((naga_f2u32(index_1) - 1u)*160+96)), asfloat(regions.Load4((naga_f2u32(index_1) - 1u)*160+112)), asfloat(regions.Load4((naga_f2u32(index_1) - 1u)*160+128)), asfloat(regions.Load4((naga_f2u32(index_1) - 1u)*160+144)));
    float _e10 = viewport.z;
    float2 p_4 = (position_1 / (_e10).xx);
    const float _e17 = rounded(g_1.round0_, g_1.radii0_, g_1.tint.y, p_4);
    const float _e22 = rounded(g_1.round1_, g_1.radii1_, g_1.tint.z, p_4);
    k_1 = (_e17 * _e22);
    float _e25 = k_1;
    const float _e28 = faded(g_1.fade_box, g_1.fade, p_4);
    k_1 = (_e25 * _e28);
    if ((g_1.tint.w > 0.5)) {
        Region o_1 = ConstructRegion(asfloat(regions.Load4((naga_f2u32(g_1.tint.w) - 1u)*160+0)), asfloat(regions.Load4((naga_f2u32(g_1.tint.w) - 1u)*160+16)), asfloat(regions.Load4((naga_f2u32(g_1.tint.w) - 1u)*160+32)), asfloat(regions.Load4((naga_f2u32(g_1.tint.w) - 1u)*160+48)), asfloat(regions.Load4((naga_f2u32(g_1.tint.w) - 1u)*160+64)), asfloat(regions.Load4((naga_f2u32(g_1.tint.w) - 1u)*160+80)), asfloat(regions.Load4((naga_f2u32(g_1.tint.w) - 1u)*160+96)), asfloat(regions.Load4((naga_f2u32(g_1.tint.w) - 1u)*160+112)), asfloat(regions.Load4((naga_f2u32(g_1.tint.w) - 1u)*160+128)), asfloat(regions.Load4((naga_f2u32(g_1.tint.w) - 1u)*160+144)));
        float _e42 = k_1;
        const float _e45 = faded(o_1.fade_box, o_1.fade, p_4);
        k_1 = (_e42 * _e45);
    }
    float _e47 = k_1;
    return _e47;
}

float4 zgx_fitted(Vertex v_6)
{
    bool local_3 = (bool)0;

    if (!((v_6.options.w < 0.5))) {
        local_3 = (v_6.options.z > 0.5);
    } else {
        local_3 = true;
    }
    bool _e13 = local_3;
    if (_e13) {
        return v_6.border;
    }
    float4 r_3 = max(v_6.border, (0.0).xxxx);
    float2 s = v_6.fade.zw;
    return (r_3 * min(min(min((s.x / max((r_3.x + r_3.y), 1e-6)), (s.x / max((r_3.w + r_3.z), 1e-6))), min((s.y / max((r_3.x + r_3.w), 1e-6)), (s.y / max((r_3.y + r_3.z), 1e-6)))), 1.0));
}

float shadow_outside(Out v_7)
{
    float spread = v_7.mask.y;
    float4 box_1 = float4(((v_7.fade.xy - v_7.uv) + (spread).xx), (v_7.fade.zw - ((2.0 * spread)).xx));
    float4 radii_1 = ((v_7.border > ZeroValuefloat4()) ? (v_7.border - (spread).xxxx) : (v_7.shape.x).xxxx);
    const float _e29 = rounded(box_1, radii_1, 0.0, v_7.point_);
    return (1.0 - _e29);
}

float edge_blur(float d, float sigma)
{
    float x = (d / (sigma * 1.4142135));
    float x2_ = (x * x);
    float e = (sign(x) * sqrt((1.0 - exp(((-(x2_) * (1.2732395 + (0.147 * x2_))) / (1.0 + (0.147 * x2_)))))));
    return (0.5 - (0.5 * e));
}

float2 centred(float2 at, float4 box)
{
    float _e9 = viewport.z;
    float _e20 = viewport.z;
    return ((at - (round((((box.xy + (box.zw * 0.5)) * _e9) * 64.0)) / (64.0).xx)) / (_e20).xx);
}

bool zgx_reaches(float4 r_1, float2 half_)
{
    return (max(max(r_1.x, r_1.y), max(r_1.z, r_1.w)) > min(half_.x, half_.y));
}

float4 zgx_past_middle(float4 r_2, float2 size, float2 p_3, float2 c)
{
    float2 half_2 = (size * 0.5);
    float2 part = min(max(half_2.xx, float2(r_2.x, r_2.w)), (size.xx - float2(r_2.y, r_2.z)));
    bool2 right_1 = ((p_3.x).xx > part);
    float2 toward_1 = (c.x * (right_1 ? (1.0).xx : (-1.0).xx));
    float rt = (right_1.x ? r_2.y : r_2.x);
    float rb = (right_1.y ? r_2.z : r_2.w);
    float2 qt = ((float2(toward_1.x, -(c.y)) - half_2) + (rt).xx);
    float2 qb = ((float2(toward_1.y, c.y) - half_2) + (rb).xx);
    float dt = ((length(max(qt, (0.0).xx)) + min(max(qt.x, qt.y), 0.0)) - rt);
    float db = ((length(max(qb, (0.0).xx)) + min(max(qb.x, qb.y), 0.0)) - rb);
    return ((db > dt) ? float4(toward_1.y, c.y, rb, (right_1.y ? 2.0 : -2.0)) : float4(toward_1.x, -(c.y), rt, (right_1.x ? 1.0 : 0.0)));
}

float3 supercircle(float2 a_1, float2 t)
{
    float high = max(a_1.x, a_1.y);
    float low = min(a_1.x, a_1.y);
    float s_1 = clamp((low / max(high, 1e-20)), 0.0, 1.0);
    float p_5 = (((((((3.15601 - (0.926054 * s_1)) * s_1) - 3.64122) * s_1) + 1.26803) * s_1) + 0.268531);
    float dp = (((((9.46803 - (3.704216 * s_1)) * s_1) - 7.28244) * s_1) + 1.26803);
    float bulge = (1.0 / (1.0 - ((s_1 * s_1) * p_5)));
    float along_1 = (((-(bulge) * bulge) * s_1) * ((2.0 * p_5) + (s_1 * dp)));
    float2 ds = ((a_1.y > a_1.x) ? float2((1.0 / max(high, 1e-20)), (-(low) / max((high * high), 1e-20))) : float2((-(low) / max((high * high), 1e-20)), (1.0 / max(high, 1e-20))));
    float reach = length(a_1);
    float2 round_ = ((a_1 / (max(reach, 1e-20)).xx) + (along_1 * ds));
    float2 v_10 = max(((a_1 * 1.528665) - (0.528665).xx), (0.0).xx);
    float vs_1 = length(v_10);
    float2 circle = (v_10 / (max(vs_1, 1e-20)).xx);
    float k_3 = ((a_1.y > a_1.x) ? t.x : t.y);
    return float3((lerp(((reach + 1.0) - bulge), ((vs_1 * 0.65416557) + 0.34583443), k_3) - 1.0), lerp(round_, circle, k_3));
}

float3 corner_edge(float2 at_1, float radius, float2 size_1)
{
    bool local_4 = (bool)0;

    float reach_1 = (radius * 1.528665);
    if (!((at_1.x >= reach_1))) {
        local_4 = (at_1.y >= reach_1);
    } else {
        local_4 = true;
    }
    bool _e13 = local_4;
    if (_e13) {
        return ((at_1.x < at_1.y) ? float3(-(at_1.x), 1.0, 0.0) : float3(-(at_1.y), 0.0, 1.0));
    }
    float2 t_3 = clamp(((2.891557).xx - ((1.4457785 * size_1) / (reach_1).xx)), (0.0).xx, (1.0).xx);
    const float3 _e47 = supercircle(max((((reach_1).xx - at_1) / (reach_1).xx), (0.0).xx), t_3);
    float slope = length(_e47.yz);
    if ((slope < 1e-5)) {
        return float3((_e47.x * reach_1), 1.0, 0.0);
    }
    return float3(((_e47.x * reach_1) / min(slope, 1.5)), (abs(_e47.yz) / (slope).xx));
}

float3 ZeroValuefloat3() {
    return (float3)0;
}

uint2 NagaDimensions2D(Texture2D<float4> tex)
{
    uint4 ret;
    tex.GetDimensions(0, ret.x, ret.y, ret.z);
    return ret.xy;
}

float4 shade_texel(Out input, float4 given, bool has_texel, bool tiles)
{
    Out v_8 = (Out)0;
    float4 color_1 = (float4)0;
    bool local_5 = (bool)0;
    bool local_6 = (bool)0;
    bool right = (bool)0;
    bool bottom = (bool)0;
    float corner = (float)0;
    float2 toward = (float2)0;
    float2 side = ZeroValuefloat2();
    float limit = 0.5;
    bool local_7 = (bool)0;
    bool local_8 = (bool)0;
    bool local_9 = (bool)0;
    bool local_10 = (bool)0;
    bool local_11 = (bool)0;
    float3 edge = ZeroValuefloat3();
    bool local_12 = (bool)0;
    float3 inner = ZeroValuefloat3();
    float inside = (float)0;
    bool local_13 = (bool)0;
    float2 radii = (float2)0;
    bool local_14 = (bool)0;
    bool premultiplied_1 = false;
    float3 rgb = ZeroValuefloat3();
    float scale = 1.0;
    float4 tex = (float4)0;

    v_8 = input;
    float _e7 = v_8.options.z;
    if ((_e7 < 0.5)) {
        float4 _e12 = v_8.position;
        float _e16 = viewport.z;
        v_8.point_ = (_e12.xy / (_e16).xx);
    }
    float4 _e20 = v_8.color;
    color_1 = _e20;
    float _e24 = v_8.options.z;
    if ((_e24 < 0.5)) {
        float _e31 = v_8.shape.w;
        if (!((_e31 > 0.5))) {
            float _e39 = v_8.shape.z;
            local_6 = (_e39 > 0.0);
        } else {
            local_6 = true;
        }
        bool _e43 = local_6;
        local_5 = _e43;
    } else {
        local_5 = false;
    }
    bool _e45 = local_5;
    if (_e45) {
        float4 _e47 = v_8.position;
        float4 _e50 = v_8.fade;
        const float2 _e51 = centred(_e47.xy, _e50);
        right = (_e51.x > 0.0);
        bottom = (_e51.y > 0.0);
        float _e62 = v_8.shape.x;
        corner = _e62;
        toward = abs(_e51);
        float _e72 = v_8.options.w;
        if ((_e72 > 0.5)) {
            float _e77 = v_8.border.x;
            float _e80 = v_8.border.y;
            bool _e81 = right;
            float _e85 = v_8.border.w;
            float _e88 = v_8.border.z;
            bool _e89 = right;
            bool _e91 = bottom;
            corner = (_e91 ? (_e89 ? _e88 : _e85) : (_e81 ? _e80 : _e77));
            float _e95 = v_8.shape.w;
            if ((_e95 < 1.5)) {
                float4 _e101 = v_8.border;
                float4 _e103 = v_8.fade;
                const bool _e107 = zgx_reaches(_e101, (_e103.zw * 0.5));
                local_7 = _e107;
            } else {
                local_7 = false;
            }
            bool _e109 = local_7;
            if (_e109) {
                float4 _e111 = v_8.border;
                float4 _e113 = v_8.fade;
                float2 _e116 = v_8.point_;
                float4 _e118 = v_8.fade;
                const float4 _e121 = zgx_past_middle(_e111, _e113.zw, (_e116 - _e118.xy), _e51);
                toward = _e121.xy;
                corner = _e121.z;
                right = (_e121.w > 0.0);
                bottom = (abs(_e121.w) > 1.5);
                bool _e135 = right;
                bool _e136 = bottom;
                side = (bool2(_e135, _e136) ? (1.0).xx : (-1.0).xx);
                limit = 1.0;
            }
        }
        float _e140 = corner;
        float _e144 = v_8.fade.z;
        float _e147 = v_8.fade.w;
        float _e149 = limit;
        float radius_2 = clamp(_e140, 0.0, (min(_e144, _e147) * _e149));
        float2 _e152 = toward;
        float4 _e154 = v_8.fade;
        float2 q_1 = (_e152 - ((_e154.zw * 0.5) - (radius_2).xx));
        if (tiles) {
            float _e165 = v_8.shape.y;
            local_8 = (_e165 > 0.0);
        } else {
            local_8 = false;
        }
        bool _e169 = local_8;
        if (_e169) {
            float _e174 = v_8.shape.z;
            local_9 = (_e174 > 0.0);
        } else {
            local_9 = false;
        }
        bool _e178 = local_9;
        if (_e178) {
            float _e183 = v_8.shape.w;
            local_10 = (_e183 < 1.5);
        } else {
            local_10 = false;
        }
        bool _e187 = local_10;
        if (_e187) {
            bool _e190 = right;
            bool _e192 = bottom;
            float _e197 = v_8.shape.y;
            float _e204 = v_8.shape.z;
            float _e212 = v_8.shape.z;
            float _e220 = v_8.shape.y;
            float4 _e224 = v_8.options;
            float4 _e232 = atlas.SampleLevel(tex_sampler, ((((float2(float(_e190), float(_e192)) * (_e197 + 1.0)) + (saturate(((((radius_2 + (4.0 * _e204))).xx - q_1) / ((radius_2 + (8.0 * _e212))).xx)) * _e220)) - _e224.xy) / float2(NagaDimensions2D(atlas))), 0.0);
            float held = dot(_e232.wy, float2(0.99610895, 0.0038910506));
            float d_2 = ((length(max(q_1, ZeroValuefloat2())) + min(max(q_1.x, q_1.y), 0.0)) - radius_2);
            float _e249 = color_1.w;
            Out _e250 = v_8;
            const float _e251 = shadow_outside(_e250);
            float _e254 = v_8.shape.z;
            const float _e255 = edge_blur(d_2, _e254);
            float _e261 = v_8.options.w;
            color_1.w = (_e249 * (_e251 * saturate((held + ((_e261 > 1.5) ? 0.0 : (_e255 - 0.5))))));
        } else {
            float2 outside = max(q_1, ZeroValuefloat2());
            float reach_2 = length(outside);
            float _e274 = v_8.shape.w;
            if ((_e274 > 1.5)) {
                local_11 = (radius_2 > 0.0);
            } else {
                local_11 = false;
            }
            bool continuous = local_11;
            if (continuous) {
                float4 _e286 = v_8.fade;
                float4 _e293 = v_8.fade;
                const float3 _e295 = corner_edge(((_e286.zw * 0.5) - abs(_e51)), radius_2, _e293.zw);
                edge = _e295;
            }
            float _e304 = edge.x;
            float distance_ = (continuous ? _e304 : ((reach_2 + min(max(q_1.x, q_1.y), 0.0)) - radius_2));
            float3 _e323 = edge;
            float2 gradient = (continuous ? _e323.yz : ((reach_2 > 0.0) ? (outside / (max(reach_2, 1e-20)).xx) : ((q_1.x > q_1.y) ? float2(1.0, 0.0) : float2(0.0, 1.0))));
            float _e328 = viewport.z;
            float2 slope_1 = (gradient / (_e328).xx);
            float _e333 = v_8.shape.y;
            if ((_e333 < 0.0)) {
                float _e338 = v_8.shape.x;
                uint a_2 = naga_f2u32(_e338);
                float _e342 = v_8.shape.z;
                uint b_2 = naga_f2u32(_e342);
                float4 sides = (float4(float((a_2 & 4095u)), float((a_2 >> 12u)), float((b_2 & 4095u)), float((b_2 >> 12u))) / (16.0).xxxx);
                bool _e362 = right;
                float across = (_e362 ? sides.y : sides.w);
                bool _e366 = bottom;
                float down = (_e366 ? sides.z : sides.x);
                float4 _e369 = v_8.fade;
                float4 _e374 = v_8.fade;
                float4 box_2 = float4((_e369.xy + sides.wx), max(((_e374.zw - sides.wx) - sides.yz), ZeroValuefloat2()));
                float _e387 = limit;
                float2 inner_cap = ((_e387 > 0.75) ? (radius_2).xx : (box_2.zw * 0.5));
                float inner_radius = clamp((radius_2 - ((across + down) * 0.5)), 0.0, min(inner_cap.x, inner_cap.y));
                float4 _e401 = v_8.position;
                const float2 _e403 = centred(_e401.xy, box_2);
                float2 _e404 = side;
                float4 _e407 = v_8.position;
                const float2 _e409 = centred(_e407.xy, box_2);
                float2 _e411 = side;
                float2 iq = (((_e411 == ZeroValuefloat2()) ? abs(_e409) : (_e403 * _e404)) - ((box_2.zw * 0.5) - (inner_radius).xx));
                if (continuous) {
                    local_12 = (inner_radius > 0.0);
                } else {
                    local_12 = false;
                }
                bool curved = local_12;
                if (curved) {
                    float4 _e433 = v_8.position;
                    const float2 _e435 = centred(_e433.xy, box_2);
                    const float3 _e439 = corner_edge(((box_2.zw * 0.5) - abs(_e435)), inner_radius, box_2.zw);
                    inner = _e439;
                }
                float _e451 = inner.x;
                inside = (curved ? _e451 : ((length(max(iq, ZeroValuefloat2())) + min(max(iq.x, iq.y), 0.0)) - inner_radius));
                if ((across != down)) {
                    local_13 = !(curved);
                } else {
                    local_13 = false;
                }
                bool _e459 = local_13;
                if (_e459) {
                    radii = clamp(((radius_2).xx - float2(across, down)), ZeroValuefloat2(), inner_cap);
                    float2 _e466 = radii;
                    float _e469 = radii.x;
                    float _e471 = radii.y;
                    radii = (((min(_e469, _e471) <= 0.0)).xx ? ZeroValuefloat2() : _e466);
                    float2 _e479 = radii;
                    float2 eq = ((iq - (inner_radius).xx) + _e479);
                    float _e483 = radii.x;
                    float _e487 = radii.y;
                    inside = max((eq.x - _e483), (eq.y - _e487));
                    if ((min(eq.x, eq.y) > 0.0)) {
                        float _e496 = radii.x;
                        float _e498 = radii.y;
                        if ((min(_e496, _e498) > 0.0)) {
                            float2 _e502 = radii;
                            float k0_ = length((eq / _e502));
                            float2 _e505 = radii;
                            float2 _e506 = radii;
                            float k1_ = length((eq / (_e505 * _e506)));
                            inside = ((k0_ * (k0_ - 1.0)) / k1_);
                        } else {
                            inside = length(eq);
                        }
                    }
                }
                float aa = (continuous ? (slope_1.x + slope_1.y) : length(slope_1));
                float _e521 = inner.y;
                float _e523 = inner.z;
                float _e527 = viewport.z;
                float inner_aa = (curved ? ((_e521 + _e523) / _e527) : aa);
                float _e532 = inside;
                if ((box_2.z > 0.0)) {
                    local_14 = (box_2.w > 0.0);
                } else {
                    local_14 = false;
                }
                bool _e545 = local_14;
                float hollow = (_e545 ? saturate((0.5 - (_e532 / inner_aa))) : 0.0);
                float _e548 = color_1.w;
                color_1.w = (_e548 * max((saturate((0.5 - (distance_ / aa))) - hollow), 0.0));
            } else {
                float _e559 = v_8.shape.z;
                if ((_e559 > 0.0)) {
                    float _e564 = v_8.shape.w;
                    if ((_e564 < 1.5)) {
                        float _e568 = color_1.w;
                        Out _e569 = v_8;
                        const float _e570 = shadow_outside(_e569);
                        color_1.w = (_e568 * _e570);
                    }
                    float _e573 = color_1.w;
                    float _e576 = v_8.shape.z;
                    const float _e577 = edge_blur(distance_, _e576);
                    float _e581 = viewport.z;
                    float _e587 = v_8.shape.z;
                    color_1.w = (_e573 * ((_e587 < 0.0015) ? saturate((0.5 - (distance_ * _e581))) : _e577));
                } else {
                    float dx = slope_1.x;
                    float dy = slope_1.y;
                    float _e603 = viewport.z;
                    float aa_1 = (continuous ? (dx + dy) : max(((radius_2 <= 0.0) ? max(dx, dy) : length(slope_1)), min(0.5, (1.0 / _e603))));
                    float outer = saturate((0.5 - (distance_ / aa_1)));
                    float _e616 = v_8.shape.y;
                    float inner_1 = saturate((0.5 - ((distance_ + _e616) / aa_1)));
                    float _e623 = v_8.border.w;
                    float ba = (_e623 * (outer - inner_1));
                    float _e627 = color_1.w;
                    float fa = (_e627 * (outer - ba));
                    float alpha = (ba + fa);
                    float4 _e633 = v_8.border;
                    float4 _e636 = color_1;
                    float3 rgb_2 = ((alpha > 0.0) ? (((_e633.xyz * ba) + (_e636.xyz * fa)) / (max(alpha, 1e-5)).xxx) : ZeroValuefloat3());
                    color_1 = float4(rgb_2, alpha);
                }
            }
        }
    }
    float _e656 = v_8.options.y;
    if ((_e656 > 0.5)) {
        tex = given;
        if (!(has_texel)) {
            float2 _e664 = v_8.uv;
            float4 _e666 = atlas.SampleBias(tex_sampler, _e664, -0.5);
            tex = _e666;
        }
        float _e669 = v_8.options.y;
        if ((_e669 > 1.5)) {
            premultiplied_1 = true;
            float4 _e673 = color_1;
            float4 _e675 = tex;
            float _e679 = color_1.w;
            rgb = ((_e673.xyz * _e675.xyz) * _e679);
            float _e683 = color_1.w;
            float _e685 = tex.w;
            color_1.w = (_e683 * _e685);
        } else {
            float4 _e687 = color_1;
            float4 _e689 = tex;
            float _e693 = color_1.w;
            float _e695 = tex.w;
            float _e698 = v_8.options.y;
            float4 _e699 = color_1;
            const float _e701 = firmness(_e698, _e699.xyz);
            const float _e702 = firm(_e695, _e701);
            color_1 = float4((_e687.xyz * _e689.xyz), (_e693 * _e702));
        }
    }
    float _e707 = v_8.options.x;
    if ((_e707 > 0.0)) {
        float2 _e711 = v_8.point_;
        float4 _e713 = v_8.fade;
        float4 _e717 = v_8.fade;
        float4 _e720 = v_8.fade;
        float2 _e724 = v_8.point_;
        float2 distance_1 = min((_e711 - _e713.xy), ((_e717.xy + _e720.zw) - _e724));
        float _e732 = v_8.options.x;
        float f_1 = saturate((min(distance_1.x, distance_1.y) / _e732));
        float _e736 = color_1.w;
        color_1.w = (_e736 * f_1);
        float _e738 = scale;
        scale = (_e738 * f_1);
    }
    float _e742 = v_8.mask.x;
    if ((_e742 > 0.5)) {
        float _e747 = v_8.mask.x;
        float4 _e749 = v_8.position;
        const float _e751 = region(_e747, _e749.xy);
        float _e753 = color_1.w;
        color_1.w = (_e753 * _e751);
        float _e755 = scale;
        scale = (_e755 * _e751);
    }
    float _e759 = v_8.mask.x;
    float4 _e760 = color_1;
    float _e763 = color_1.w;
    float _e766 = color_1.w;
    float3 _e768 = rgb;
    float _e769 = scale;
    float _e772 = color_1.w;
    bool _e774 = premultiplied_1;
    const float4 _e776 = tinted(_e759, (_e774 ? float4((_e768 * _e769), _e772) : float4((_e760.xyz * _e763), _e766)));
    return _e776;
}

float4 shade(Out input_1)
{
    const float4 _e4 = shade_texel(input_1, ZeroValuefloat4(), false, true);
    return _e4;
}

float4 basic(Basic v_9)
{
    if ((v_9.texture_ > 0.5)) {
        float4 tex_1 = atlas.SampleBias(tex_sampler, v_9.uv, -0.5);
        const float _e13 = firm(tex_1.w, v_9.firmness);
        float a_3 = (v_9.color.w * _e13);
        return float4(((v_9.color.xyz * tex_1.xyz) * ((v_9.texture_ > 1.5) ? v_9.color.w : a_3)), a_3);
    }
    return float4((v_9.color.xyz * v_9.color.w), v_9.color.w);
}

Out ConstructOut(float4 arg0, float2 arg1, float4 arg2, float2 arg3, float4 arg4, float4 arg5, float4 arg6, float4 arg7, float4 arg8) {
    Out ret = (Out)0;
    ret.position = arg0;
    ret.uv = arg1;
    ret.color = arg2;
    ret.point_ = arg3;
    ret.fade = arg4;
    ret.options = arg5;
    ret.shape = arg6;
    ret.border = arg7;
    ret.mask = arg8;
    return ret;
}

VertexOutput_vs vs(Vertex v, uint i : SV_VertexID)
{
    float2 p = (float2)0;
    float2 along = (float2)0;
    bool local = (bool)0;
    float2 position = (float2)0;
    float w = 1.0;

    float2 corner_1 = float2(float((i & 1u)), float((i >> 1u)));
    p = (v.rect.xy + (corner_1 * v.rect.zw));
    along = corner_1;
    if ((v.options.z < 0.5)) {
        local = (v.shape.w > 0.5);
    } else {
        local = false;
    }
    bool _e28 = local;
    if (_e28) {
        float s_2 = viewport.z;
        float2 _e32 = p;
        float2 _e33 = p;
        float2 _e41 = p;
        float2 _e49 = p;
        float2 _e57 = p;
        float2 out_ = ((_e57 == v.fade.xy) ? (floor(((_e49 * s_2) + (0.001).xx)) / (s_2).xx) : ((_e41 == (v.fade.xy + v.fade.zw)) ? (ceil(((_e33 * s_2) - (0.001).xx)) / (s_2).xx) : _e32));
        float2 _e68 = p;
        along = ((out_ != _e68) ? ((out_ - v.rect.xy) / v.rect.zw) : corner_1);
        p = out_;
    }
    float2 _e71 = p;
    position = _e71;
    if ((v.options.z > 0.5)) {
        float2 _e79 = p;
        float2 _e86 = p;
        position = float2((dot(v.shape.xy, _e79) + v.border.x), (dot(v.shape.zw, _e86) + v.border.y));
    }
    if ((v.options.z > 1.5)) {
        float2 _e100 = p;
        w = max((dot(v.border.zw, _e100) + 1.0), 0.0001);
    }
    float _e107 = position.x;
    float _e110 = viewport.x;
    float _e114 = w;
    float _e116 = w;
    float _e118 = position.y;
    float _e121 = viewport.y;
    float _e127 = w;
    float2 _e131 = along;
    float2 _e137 = p;
    const float4 _e141 = zgx_fitted(v);
    const Out out_1 = ConstructOut(float4((((_e107 / _e110) * 2.0) - _e114), (_e116 - ((_e118 / _e121) * 2.0)), 0.0, _e127), (v.uv.xy + (_e131 * v.uv.zw)), v.color, _e137, v.fade, v.options, v.shape, _e141, v.mask);
    const VertexOutput_vs out_1_ = { out_1.uv, out_1.color, out_1.point_, out_1.fade, out_1.options, out_1.shape, out_1.border, out_1.mask, out_1.position };
    return out_1_;
}

float4 fs(FragmentInput_fs fragmentinput_fs) : SV_Target0
{
    Out v_1 = { fragmentinput_fs.position_3, fragmentinput_fs.uv_2, fragmentinput_fs.color_3, fragmentinput_fs.point_1, fragmentinput_fs.fade_1, fragmentinput_fs.options_2, fragmentinput_fs.shape_1, fragmentinput_fs.border_1, fragmentinput_fs.mask_1 };
    const float4 _e1 = shade(v_1);
    return _e1;
}

float4 fs_plain(FragmentInput_fs_plain fragmentinput_fs_plain) : SV_Target0
{
    Out v_2 = { fragmentinput_fs_plain.position_4, fragmentinput_fs_plain.uv_3, fragmentinput_fs_plain.color_4, fragmentinput_fs_plain.point_2, fragmentinput_fs_plain.fade_2, fragmentinput_fs_plain.options_3, fragmentinput_fs_plain.shape_2, fragmentinput_fs_plain.border_2, fragmentinput_fs_plain.mask_2 };
    const float4 _e4 = shade_texel(v_2, ZeroValuefloat4(), false, false);
    return _e4;
}

Both ConstructBoth(float4 arg0, float4 arg1) {
    Both ret = (Both)0;
    ret.retained = arg0;
    ret.drawable = arg1;
    return ret;
}

Both fs_both(FragmentInput_fs_both fragmentinput_fs_both)
{
    Out v_3 = { fragmentinput_fs_both.position_5, fragmentinput_fs_both.uv_4, fragmentinput_fs_both.color_5, fragmentinput_fs_both.point_3, fragmentinput_fs_both.fade_3, fragmentinput_fs_both.options_4, fragmentinput_fs_both.shape_3, fragmentinput_fs_both.border_3, fragmentinput_fs_both.mask_3 };
    const float4 _e1 = shade(v_3);
    const Both both = ConstructBoth(_e1, _e1);
    return both;
}

VertexOutput_vs_basic vs_basic(float4 rect : LOC0, float4 uv : LOC1, float4 color : LOC2, float4 options : LOC4, uint i_1 : SV_VertexID)
{
    Basic o = (Basic)0;

    float2 corner_2 = float2(float((i_1 & 1u)), float((i_1 >> 1u)));
    float2 p_6 = (rect.xy + (corner_2 * rect.zw));
    float _e21 = viewport.x;
    float _e31 = viewport.y;
    o.position = float4((((p_6.x / _e21) * 2.0) - 1.0), (1.0 - ((p_6.y / _e31) * 2.0)), 0.0, 1.0);
    o.uv = (uv.xy + (corner_2 * uv.zw));
    o.color = color;
    o.texture_ = options.y;
    const float _e50 = firmness(options.y, color.xyz);
    o.firmness = _e50;
    Basic _e51 = o;
    const Basic basic_1 = _e51;
    const VertexOutput_vs_basic basic_1_ = { basic_1.uv, basic_1.color, basic_1.texture_, basic_1.firmness, basic_1.position };
    return basic_1_;
}

float4 fs_basic(FragmentInput_fs_basic fragmentinput_fs_basic) : SV_Target0
{
    Basic v_4 = { fragmentinput_fs_basic.position_7, fragmentinput_fs_basic.uv_6, fragmentinput_fs_basic.color_7, fragmentinput_fs_basic.texture_1, fragmentinput_fs_basic.firmness_2 };
    const float4 _e1 = basic(v_4);
    return _e1;
}

Both fs_basic_both(FragmentInput_fs_basic_both fragmentinput_fs_basic_both)
{
    Basic v_5 = { fragmentinput_fs_basic_both.position_8, fragmentinput_fs_basic_both.uv_7, fragmentinput_fs_basic_both.color_8, fragmentinput_fs_basic_both.texture_2, fragmentinput_fs_basic_both.firmness_3 };
    const float4 _e1 = basic(v_5);
    const Both both_1 = ConstructBoth(_e1, _e1);
    return both_1;
}
