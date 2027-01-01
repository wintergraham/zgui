struct NagaConstants {
    int first_vertex;
    int first_instance;
    uint other;
};
cbuffer NagaConstantsBuffer : register(b0) { NagaConstants _NagaConstants; }

struct Blur {
    float4 bounds;
    float4 effect;
    float4 area;
    float4 shape;
    float4 ramp;
    uint4 slots;
    float4 round0_;
    float4 radii0_;
    float4 round1_;
    float4 radii1_;
};

struct Slot {
    float4 atlas;
    float4 region;
    uint4 owner;
};

struct Vertex {
    float4 p : SV_Position;
    nointerpolation uint index : LOC0;
};

struct Blend {
    float4 color;
    float weight;
    int _end_pad_0;
    int _end_pad_1;
    int _end_pad_2;
};

struct Both {
    float4 retained : SV_Target0;
    float4 drawable : SV_Target1;
};

struct Mixed {
    float4 color : SV_Target0;
    float4 amount : SV_Target1;
};

Texture2D<float4> source : register(t0);
Texture2D<float4> original : register(t1);
ByteAddressBuffer blurs : register(t2);
ByteAddressBuffer slots : register(t3);
SamplerState linear_ : register(s0);

struct VertexOutput_vs {
    nointerpolation uint index_1 : LOC0;
    float4 p_7 : SV_Position;
};

struct FragmentInput_fs_reduce {
    nointerpolation uint index_2 : LOC0;
    float4 p_8 : SV_Position;
};

struct FragmentInput_fs_reduce4_ {
    nointerpolation uint index_3 : LOC0;
    float4 p_9 : SV_Position;
};

struct FragmentInput_fs_across {
    nointerpolation uint index_4 : LOC0;
    float4 p_10 : SV_Position;
};

struct FragmentInput_fs_down {
    nointerpolation uint index_5 : LOC0;
    float4 p_11 : SV_Position;
};

struct FragmentInput_fs {
    nointerpolation uint index_6 : LOC0;
    float4 p_12 : SV_Position;
};

struct FragmentInput_fs_both {
    nointerpolation uint index_7 : LOC0;
    float4 p_13 : SV_Position;
};

struct FragmentInput_fs_mix {
    nointerpolation uint index_8 : LOC0;
    float4 p_14 : SV_Position;
};

float sigma(Blur b, float2 p)
{
    float t = 1.0;

    if ((b.slots.w == 1u)) {
        float t_1 = clamp((dot(p, b.ramp.xy) + b.ramp.z), 0.0, 1.0);
        return ((b.effect.z * t_1) * t_1);
    }
    float4 r = b.ramp;
    if (all((r <= (0.0).xxxx))) {
        return b.effect.z;
    }
    float2 hi_1 = (b.bounds.xy + b.bounds.zw);
    if ((r.x > 0.0)) {
        float _e36 = t;
        t = min(_e36, clamp(((p.y - b.bounds.y) / r.x), 0.0, 1.0));
    }
    if ((r.y > 0.0)) {
        float _e50 = t;
        t = min(_e50, clamp(((hi_1.x - p.x) / r.y), 0.0, 1.0));
    }
    if ((r.z > 0.0)) {
        float _e63 = t;
        t = min(_e63, clamp(((hi_1.y - p.y) / r.z), 0.0, 1.0));
    }
    if ((r.w > 0.0)) {
        float _e76 = t;
        t = min(_e76, clamp(((p.x - b.bounds.x) / r.w), 0.0, 1.0));
    }
    float _e89 = t;
    float _e91 = t;
    return ((b.effect.z * _e89) * _e91);
}

float4 tap(int2 start, int x_2, int y_2, float2 size)
{
    float4 _e14 = source.SampleLevel(linear_, ((float2(asint(asuint(start) + asuint(int2(x_2, y_2)))) + (1.0).xx) / size), 0.0);
    return _e14;
}

int2 mirrored(int2 x_3, int2 lo, int2 hi)
{
    int2 m = ((x_3 < lo) ? asint(asuint(asint(asuint(asint(asuint(int(2)) * asuint(lo))) - asuint((int(1)).xx))) - asuint(x_3)) : x_3);
    return clamp(((m >= hi) ? asint(asuint(asint(asuint(asint(asuint(int(2)) * asuint(hi))) - asuint((int(1)).xx))) - asuint(m)) : m), lo, asint(asuint(hi) - asuint((int(1)).xx)));
}

int mirror(int x_4, int n)
{
    int m_1 = ((x_4 < int(0)) ? asint(asuint(int(-1)) - asuint(x_4)) : x_4);
    return clamp(((m_1 >= n) ? asint(asuint(asint(asuint(asint(asuint(int(2)) * asuint(n))) - asuint(int(1)))) - asuint(m_1)) : m_1), int(0), asint(asuint(n) - asuint(int(1))));
}

int2 naga_f2i32(float2 value) {
    return int2(clamp(value, -2147483600.0, 2147483500.0));
}

int naga_f2i32(float value) {
    return int(clamp(value, -2147483600.0, 2147483500.0));
}

Slot ConstructSlot(float4 arg0, float4 arg1, uint4 arg2) {
    Slot ret = (Slot)0;
    ret.atlas = arg0;
    ret.region = arg1;
    ret.owner = arg2;
    return ret;
}

uint2 NagaDimensions2D(Texture2D<float4> tex)
{
    uint4 ret;
    tex.GetDimensions(0, ret.x, ret.y, ret.z);
    return ret.xy;
}

float4 along(Vertex v_7, int2 step_)
{
    float ratio = (float)0;
    float w = 1.0;
    float4 sum_2 = (float4)0;
    float total = 1.0;
    int i_1 = int(1);
    bool local_2 = (bool)0;
    int k = (int)0;

    Slot s = ConstructSlot(asfloat(slots.Load4(v_7.index*48+0)), asfloat(slots.Load4(v_7.index*48+16)), asuint(slots.Load4(v_7.index*48+32)));
    int2 o = naga_f2i32(s.atlas.xy);
    int2 n_1 = naga_f2i32(s.atlas.zw);
    int2 l = asint(asuint(naga_f2i32(v_7.p.xy)) - asuint(o));
    float st = s.region.w;
    int r_1 = clamp(naga_f2i32(ceil((3.0 * st))), int(0), int(32));
    float q = exp((-0.5 / (st * st)));
    float q2_ = (q * q);
    int at = dot(l, step_);
    int extent = dot(n_1, step_);
    float2 inv_size_1 = ((1.0).xx / float2(NagaDimensions2D(source)));
    float2 axis_uv = (float2(step_) * inv_size_1);
    float2 center_ = ((float2(asint(asuint(o) + asuint(l))) + (0.5).xx) * inv_size_1);
    int2 across = asint(asuint(asint(asuint(o) + asuint(l))) - asuint(asint(asuint(step_) * asuint(at))));
    ratio = q;
    float4 _e55 = source.Load(int3(asint(asuint(o) + asuint(l)), int(0)));
    sum_2 = _e55;
    uint2 loop_bound = uint2(4294967295u, 4294967295u);
    bool loop_init = true;
    while(true) {
        if (all(loop_bound == uint2(0u, 0u))) { break; }
        loop_bound -= uint2(loop_bound.y == 0u, 1u);
        if (!loop_init) {
            int _e151 = i_1;
            i_1 = asint(asuint(_e151) + asuint(int(2)));
        }
        loop_init = false;
        int _e61 = i_1;
        if ((_e61 <= r_1)) {
        } else {
            break;
        }
        {
            float _e63 = w;
            float _e64 = ratio;
            w = (_e63 * _e64);
            float _e66 = ratio;
            ratio = (_e66 * q2_);
            float wa = w;
            float _e69 = w;
            float _e70 = ratio;
            w = (_e69 * _e70);
            float _e72 = ratio;
            ratio = (_e72 * q2_);
            float _e75 = w;
            int _e76 = i_1;
            float wb = ((_e76 < r_1) ? _e75 : 0.0);
            float wab = (wa + wb);
            int _e80 = i_1;
            if ((asint(asuint(asint(asuint(at) - asuint(_e80))) - asuint(int(1))) >= int(0))) {
                int _e88 = i_1;
                local_2 = (asint(asuint(asint(asuint(at) + asuint(_e88))) + asuint(int(1))) < extent);
            } else {
                local_2 = false;
            }
            bool _e94 = local_2;
            if (_e94) {
                int _e95 = i_1;
                float2 offset = (axis_uv * (float(_e95) + (wb / wab)));
                float4 _e100 = sum_2;
                float4 _e105 = source.SampleLevel(linear_, (center_ - offset), 0.0);
                float4 _e110 = source.SampleLevel(linear_, (center_ + offset), 0.0);
                sum_2 = (_e100 + ((_e105 + _e110) * wab));
            } else {
                k = int(0);
                uint2 loop_bound_1 = uint2(4294967295u, 4294967295u);
                bool loop_init_1 = true;
                while(true) {
                    if (all(loop_bound_1 == uint2(0u, 0u))) { break; }
                    loop_bound_1 -= uint2(loop_bound_1.y == 0u, 1u);
                    if (!loop_init_1) {
                        int _e145 = k;
                        k = asint(asuint(_e145) + asuint(int(1)));
                    }
                    loop_init_1 = false;
                    int _e116 = k;
                    if ((_e116 < int(2))) {
                    } else {
                        break;
                    }
                    {
                        int _e119 = i_1;
                        int _e120 = k;
                        int j = asint(asuint(_e119) + asuint(_e120));
                        const int _e123 = mirror(asint(asuint(at) - asuint(j)), extent);
                        const int _e125 = mirror(asint(asuint(at) + asuint(j)), extent);
                        float4 _e126 = sum_2;
                        float4 _e131 = source.Load(int3(asint(asuint(across) + asuint(asint(asuint(step_) * asuint(_e123)))), int(0)));
                        float4 _e136 = source.Load(int3(asint(asuint(across) + asuint(asint(asuint(step_) * asuint(_e125)))), int(0)));
                        int _e138 = k;
                        sum_2 = (_e126 + ((_e131 + _e136) * ((_e138 == int(1)) ? wb : wa)));
                    }
                }
            }
            float _e147 = total;
            total = (_e147 + (2.0 * wab));
        }
    }
    float4 _e154 = sum_2;
    float _e155 = total;
    return (_e154 / (_e155).xxxx);
}

float coverage(Blur b_1, float2 p_1)
{
    float2 half_ = (b_1.bounds.zw * 0.5);
    float2 q_1 = ((p_1 - b_1.bounds.xy) - half_);
    float r_2 = ((q_1.y < 0.0) ? ((q_1.x > 0.0) ? b_1.shape.y : b_1.shape.x) : ((q_1.x > 0.0) ? b_1.shape.z : b_1.shape.w));
    if ((r_2 <= 0.0)) {
        return 1.0;
    }
    float2 d = ((abs(q_1) - half_) + (r_2).xx);
    float sdf = ((length(max(d, (0.0).xx)) + min(max(d.x, d.y), 0.0)) - r_2);
    return clamp((0.5 - sdf), 0.0, 1.0);
}

float kept(float4 box, float4 radii, float2 p_2)
{
    if ((box.z < 0.0)) {
        return 1.0;
    }
    float2 half_size = (box.zw * 0.5);
    float2 q_2 = ((p_2 - box.xy) - half_size);
    float radius = ((q_2.y < 0.0) ? ((q_2.x > 0.0) ? radii.y : radii.x) : ((q_2.x > 0.0) ? radii.z : radii.w));
    float2 d_1 = ((abs(q_2) - half_size) + (radius).xx);
    return clamp((0.5 - ((length(max(d_1, (0.0).xx)) + min(max(d_1.x, d_1.y), 0.0)) - radius)), 0.0, 1.0);
}

float amount(Blur b_2, float2 p_3)
{
    const float _e4 = coverage(b_2, p_3);
    const float _e8 = kept(b_2.round0_, b_2.radii0_, p_3);
    const float _e12 = kept(b_2.round1_, b_2.radii1_, p_3);
    return (((b_2.effect.x * _e4) * _e8) * _e12);
}

float4 level(Blur b_3, uint k_1, float2 p_4, float2 inv_size)
{
    Slot s_1 = ConstructSlot(asfloat(slots.Load4((b_3.slots.x + k_1)*48+0)), asfloat(slots.Load4((b_3.slots.x + k_1)*48+16)), asuint(slots.Load4((b_3.slots.x + k_1)*48+32)));
    float2 t_2 = clamp((((p_4 - s_1.region.xy) / (s_1.region.z).xx) - (0.5).xx), (0.0).xx, (s_1.atlas.zw - (1.0).xx));
    float4 _e38 = source.SampleLevel(linear_, (((s_1.atlas.xy + t_2) + (0.5).xx) * inv_size), 0.0);
    return _e38;
}

Blend ConstructBlend(float4 arg0, float arg1) {
    Blend ret = (Blend)0;
    ret.color = arg0;
    ret.weight = arg1;
    return ret;
}

uint naga_f2u32(float value) {
    return uint(clamp(value, 0.0, 4294967000.0));
}

Blend blurred(Blur b_4, float2 p_5)
{
    uint n_2 = b_4.slots.y;
    float2 inv_size_2 = ((1.0).xx / float2(NagaDimensions2D(source)));
    if ((b_4.effect.w <= 0.0)) {
        const float4 _e15 = level(b_4, 0u, p_5, inv_size_2);
        const Blend blend = ConstructBlend(_e15, 1.0);
        return blend;
    }
    const float _e18 = sigma(b_4, p_5);
    if ((_e18 <= 0.0)) {
        const Blend blend_1 = ConstructBlend((0.0).xxxx, 0.0);
        return blend_1;
    }
    if ((_e18 >= b_4.effect.y)) {
        const float4 _e29 = level(b_4, 0u, p_5, inv_size_2);
        const Blend blend_2 = ConstructBlend(_e29, 1.0);
        return blend_2;
    }
    if ((_e18 <= b_4.effect.w)) {
        const float4 _e37 = level(b_4, (n_2 - 1u), p_5, inv_size_2);
        const Blend blend_3 = ConstructBlend(_e37, (_e18 / b_4.effect.w));
        return blend_3;
    }
    float octave = log2((b_4.effect.y / _e18));
    uint k_2 = naga_f2u32(min(floor(octave), float((n_2 - 2u))));
    const float4 _e52 = level(b_4, k_2, p_5, inv_size_2);
    const float4 _e55 = level(b_4, (k_2 + 1u), p_5, inv_size_2);
    const Blend blend_4 = ConstructBlend(lerp(_e52, _e55, clamp((octave - float(k_2)), 0.0, 1.0)), 1.0);
    return blend_4;
}

float4 composite(Blur b_5, float4 p_6)
{
    Slot s_2 = ConstructSlot(asfloat(slots.Load4(b_5.slots.z*48+0)), asfloat(slots.Load4(b_5.slots.z*48+16)), asuint(slots.Load4(b_5.slots.z*48+32)));
    float4 before = original.Load(int3(asint(asuint(naga_f2i32(s_2.atlas.xy)) + asuint(naga_f2i32((p_6.xy - s_2.region.xy)))), int(0)));
    const float _e20 = amount(b_5, p_6.xy);
    if ((_e20 <= 0.0)) {
        return before;
    }
    const Blend _e24 = blurred(b_5, p_6.xy);
    return lerp(before, _e24.color, (_e20 * _e24.weight));
}

Vertex ConstructVertex(float4 arg0, uint arg1) {
    Vertex ret = (Vertex)0;
    ret.p = arg0;
    ret.index = arg1;
    return ret;
}

VertexOutput_vs vs(uint i : SV_VertexID, uint index : SV_InstanceID)
{
    float2 p_15 = ((float2(float((((_NagaConstants.first_vertex + i) << 1u) & 2u)), float(((_NagaConstants.first_vertex + i) & 2u))) * 2.0) - (1.0).xx);
    const Vertex vertex = ConstructVertex(float4(p_15, 0.0, 1.0), (_NagaConstants.first_instance + index));
    const VertexOutput_vs vertex_1 = { vertex.index, vertex.p };
    return vertex_1;
}

Blur ConstructBlur(float4 arg0, float4 arg1, float4 arg2, float4 arg3, float4 arg4, uint4 arg5, float4 arg6, float4 arg7, float4 arg8, float4 arg9) {
    Blur ret = (Blur)0;
    ret.bounds = arg0;
    ret.effect = arg1;
    ret.area = arg2;
    ret.shape = arg3;
    ret.ramp = arg4;
    ret.slots = arg5;
    ret.round0_ = arg6;
    ret.radii0_ = arg7;
    ret.round1_ = arg8;
    ret.radii1_ = arg9;
    return ret;
}

float4 fs_reduce(FragmentInput_fs_reduce fragmentinput_fs_reduce) : SV_Target0
{
    Vertex v = { fragmentinput_fs_reduce.p_8, fragmentinput_fs_reduce.index_2 };
    float4 sum = (0.0).xxxx;
    bool local = (bool)0;
    bool local_1 = (bool)0;
    int y = int(0);
    int x = (int)0;
    int y_1 = int(0);
    int x_1 = (int)0;

    Slot s_3 = ConstructSlot(asfloat(slots.Load4(v.index*48+0)), asfloat(slots.Load4(v.index*48+16)), asuint(slots.Load4(v.index*48+32)));
    Blur b_6 = ConstructBlur(asfloat(blurs.Load4(s_3.owner.x*160+0)), asfloat(blurs.Load4(s_3.owner.x*160+16)), asfloat(blurs.Load4(s_3.owner.x*160+32)), asfloat(blurs.Load4(s_3.owner.x*160+48)), asfloat(blurs.Load4(s_3.owner.x*160+64)), asuint(blurs.Load4(s_3.owner.x*160+80)), asfloat(blurs.Load4(s_3.owner.x*160+96)), asfloat(blurs.Load4(s_3.owner.x*160+112)), asfloat(blurs.Load4(s_3.owner.x*160+128)), asfloat(blurs.Load4(s_3.owner.x*160+144)));
    int f = clamp(naga_f2i32(s_3.region.z), int(1), int(8));
    int2 start_1 = asint(asuint(naga_f2i32(s_3.region.xy)) + asuint(asint(asuint(asint(asuint(naga_f2i32(v.p.xy)) - asuint(naga_f2i32(s_3.atlas.xy)))) * asuint(f))));
    int2 lo_1 = naga_f2i32(b_6.area.xy);
    int2 hi_2 = naga_f2i32(b_6.area.zw);
    if ((f > int(1))) {
        local = all((start_1 >= lo_1));
    } else {
        local = false;
    }
    bool _e44 = local;
    if (_e44) {
        local_1 = all((asint(asuint(start_1) + asuint((f).xx)) <= hi_2));
    } else {
        local_1 = false;
    }
    bool _e52 = local_1;
    if (_e52) {
        float2 size_1 = float2(NagaDimensions2D(source));
        switch(f) {
            case 2: {
                float4 _e56 = sum;
                const float4 _e59 = tap(start_1, int(0), int(0), size_1);
                sum = (_e56 + _e59);
                break;
            }
            case 4: {
                float4 _e61 = sum;
                const float4 _e64 = tap(start_1, int(0), int(0), size_1);
                sum = (_e61 + _e64);
                float4 _e66 = sum;
                const float4 _e69 = tap(start_1, int(2), int(0), size_1);
                sum = (_e66 + _e69);
                float4 _e71 = sum;
                const float4 _e74 = tap(start_1, int(0), int(2), size_1);
                sum = (_e71 + _e74);
                float4 _e76 = sum;
                const float4 _e79 = tap(start_1, int(2), int(2), size_1);
                sum = (_e76 + _e79);
                break;
            }
            case 8: {
                int2 m_2 = asint(asuint(int(2)) * asuint(naga_f2i32(v.p.xy)));
                float4 _e86 = sum;
                float4 _e89 = original.Load(int3(m_2, int(0)));
                sum = (_e86 + _e89);
                float4 _e91 = sum;
                float4 _e98 = original.Load(int3(asint(asuint(m_2) + asuint(int2(int(1), int(0)))), int(0)));
                sum = (_e91 + _e98);
                float4 _e100 = sum;
                float4 _e107 = original.Load(int3(asint(asuint(m_2) + asuint(int2(int(0), int(1)))), int(0)));
                sum = (_e100 + _e107);
                float4 _e109 = sum;
                float4 _e116 = original.Load(int3(asint(asuint(m_2) + asuint(int2(int(1), int(1)))), int(0)));
                sum = (_e109 + _e116);
                break;
            }
            default: {
                uint2 loop_bound_2 = uint2(4294967295u, 4294967295u);
                bool loop_init_2 = true;
                while(true) {
                    if (all(loop_bound_2 == uint2(0u, 0u))) { break; }
                    loop_bound_2 -= uint2(loop_bound_2.y == 0u, 1u);
                    if (!loop_init_2) {
                        int _e134 = y;
                        y = asint(asuint(_e134) + asuint(int(2)));
                    }
                    loop_init_2 = false;
                    int _e120 = y;
                    if ((_e120 < f)) {
                    } else {
                        break;
                    }
                    {
                        x = int(0);
                        uint2 loop_bound_3 = uint2(4294967295u, 4294967295u);
                        bool loop_init_3 = true;
                        while(true) {
                            if (all(loop_bound_3 == uint2(0u, 0u))) { break; }
                            loop_bound_3 -= uint2(loop_bound_3.y == 0u, 1u);
                            if (!loop_init_3) {
                                int _e131 = x;
                                x = asint(asuint(_e131) + asuint(int(2)));
                            }
                            loop_init_3 = false;
                            int _e124 = x;
                            if ((_e124 < f)) {
                            } else {
                                break;
                            }
                            {
                                float4 _e126 = sum;
                                int _e127 = x;
                                int _e128 = y;
                                const float4 _e129 = tap(start_1, _e127, _e128, size_1);
                                sum = (_e126 + _e129);
                            }
                        }
                    }
                }
                break;
            }
        }
        float4 _e137 = sum;
        return ((_e137 * 4.0) / (float(asint(asuint(f) * asuint(f)))).xxxx);
    }
    uint2 loop_bound_4 = uint2(4294967295u, 4294967295u);
    bool loop_init_4 = true;
    while(true) {
        if (all(loop_bound_4 == uint2(0u, 0u))) { break; }
        loop_bound_4 -= uint2(loop_bound_4.y == 0u, 1u);
        if (!loop_init_4) {
            int _e166 = y_1;
            y_1 = asint(asuint(_e166) + asuint(int(1)));
        }
        loop_init_4 = false;
        int _e146 = y_1;
        if ((_e146 < f)) {
        } else {
            break;
        }
        {
            x_1 = int(0);
            uint2 loop_bound_5 = uint2(4294967295u, 4294967295u);
            bool loop_init_5 = true;
            while(true) {
                if (all(loop_bound_5 == uint2(0u, 0u))) { break; }
                loop_bound_5 -= uint2(loop_bound_5.y == 0u, 1u);
                if (!loop_init_5) {
                    int _e163 = x_1;
                    x_1 = asint(asuint(_e163) + asuint(int(1)));
                }
                loop_init_5 = false;
                int _e150 = x_1;
                if ((_e150 < f)) {
                } else {
                    break;
                }
                {
                    float4 _e152 = sum;
                    int _e154 = x_1;
                    int _e155 = y_1;
                    const int2 _e158 = mirrored(asint(asuint(start_1) + asuint(int2(_e154, _e155))), lo_1, hi_2);
                    float4 _e160 = source.Load(int3(_e158, int(0)));
                    sum = (_e152 + _e160);
                }
            }
        }
    }
    float4 _e168 = sum;
    return (_e168 / (float(asint(asuint(f) * asuint(f)))).xxxx);
}

float4 fs_reduce4_(FragmentInput_fs_reduce4_ fragmentinput_fs_reduce4_) : SV_Target0
{
    Vertex v_1 = { fragmentinput_fs_reduce4_.p_9, fragmentinput_fs_reduce4_.index_3 };
    float4 sum_1 = (0.0).xxxx;

    Slot s_4 = ConstructSlot(asfloat(slots.Load4(v_1.index*48+0)), asfloat(slots.Load4(v_1.index*48+16)), asuint(slots.Load4(v_1.index*48+32)));
    int2 start_2 = asint(asuint(naga_f2i32(s_4.region.xy)) + asuint(asint(asuint(asint(asuint(naga_f2i32(v_1.p.xy)) - asuint(asint(asuint(int(2)) * asuint(naga_f2i32(s_4.atlas.xy)))))) * asuint(int(4)))));
    float2 size_2 = float2(NagaDimensions2D(source));
    float4 _e26 = sum_1;
    const float4 _e29 = tap(start_2, int(0), int(0), size_2);
    sum_1 = (_e26 + _e29);
    float4 _e31 = sum_1;
    const float4 _e34 = tap(start_2, int(2), int(0), size_2);
    sum_1 = (_e31 + _e34);
    float4 _e36 = sum_1;
    const float4 _e39 = tap(start_2, int(0), int(2), size_2);
    sum_1 = (_e36 + _e39);
    float4 _e41 = sum_1;
    const float4 _e44 = tap(start_2, int(2), int(2), size_2);
    sum_1 = (_e41 + _e44);
    float4 _e46 = sum_1;
    return _e46;
}

float4 fs_across(FragmentInput_fs_across fragmentinput_fs_across) : SV_Target0
{
    Vertex v_2 = { fragmentinput_fs_across.p_10, fragmentinput_fs_across.index_4 };
    const float4 _e4 = along(v_2, int2(int(1), int(0)));
    return _e4;
}

float4 fs_down(FragmentInput_fs_down fragmentinput_fs_down) : SV_Target0
{
    Vertex v_3 = { fragmentinput_fs_down.p_11, fragmentinput_fs_down.index_5 };
    const float4 _e4 = along(v_3, int2(int(0), int(1)));
    return _e4;
}

float4 fs(FragmentInput_fs fragmentinput_fs) : SV_Target0
{
    Vertex v_4 = { fragmentinput_fs.p_12, fragmentinput_fs.index_6 };
    Blur _e4 = ConstructBlur(asfloat(blurs.Load4(v_4.index*160+0)), asfloat(blurs.Load4(v_4.index*160+16)), asfloat(blurs.Load4(v_4.index*160+32)), asfloat(blurs.Load4(v_4.index*160+48)), asfloat(blurs.Load4(v_4.index*160+64)), asuint(blurs.Load4(v_4.index*160+80)), asfloat(blurs.Load4(v_4.index*160+96)), asfloat(blurs.Load4(v_4.index*160+112)), asfloat(blurs.Load4(v_4.index*160+128)), asfloat(blurs.Load4(v_4.index*160+144)));
    const float4 _e6 = composite(_e4, v_4.p);
    return _e6;
}

Both ConstructBoth(float4 arg0, float4 arg1) {
    Both ret = (Both)0;
    ret.retained = arg0;
    ret.drawable = arg1;
    return ret;
}

Both fs_both(FragmentInput_fs_both fragmentinput_fs_both)
{
    Vertex v_5 = { fragmentinput_fs_both.p_13, fragmentinput_fs_both.index_7 };
    Blur _e4 = ConstructBlur(asfloat(blurs.Load4(v_5.index*160+0)), asfloat(blurs.Load4(v_5.index*160+16)), asfloat(blurs.Load4(v_5.index*160+32)), asfloat(blurs.Load4(v_5.index*160+48)), asfloat(blurs.Load4(v_5.index*160+64)), asuint(blurs.Load4(v_5.index*160+80)), asfloat(blurs.Load4(v_5.index*160+96)), asfloat(blurs.Load4(v_5.index*160+112)), asfloat(blurs.Load4(v_5.index*160+128)), asfloat(blurs.Load4(v_5.index*160+144)));
    const float4 _e6 = composite(_e4, v_5.p);
    const Both both = ConstructBoth(_e6, _e6);
    return both;
}

Mixed ConstructMixed(float4 arg0, float4 arg1) {
    Mixed ret = (Mixed)0;
    ret.color = arg0;
    ret.amount = arg1;
    return ret;
}

Mixed fs_mix(FragmentInput_fs_mix fragmentinput_fs_mix)
{
    Vertex v_6 = { fragmentinput_fs_mix.p_14, fragmentinput_fs_mix.index_8 };
    Blur b_7 = ConstructBlur(asfloat(blurs.Load4(v_6.index*160+0)), asfloat(blurs.Load4(v_6.index*160+16)), asfloat(blurs.Load4(v_6.index*160+32)), asfloat(blurs.Load4(v_6.index*160+48)), asfloat(blurs.Load4(v_6.index*160+64)), asuint(blurs.Load4(v_6.index*160+80)), asfloat(blurs.Load4(v_6.index*160+96)), asfloat(blurs.Load4(v_6.index*160+112)), asfloat(blurs.Load4(v_6.index*160+128)), asfloat(blurs.Load4(v_6.index*160+144)));
    const float _e7 = amount(b_7, v_6.p.xy);
    if ((_e7 <= 0.0)) {
        const Mixed mixed = ConstructMixed((0.0).xxxx, (0.0).xxxx);
        return mixed;
    }
    const Blend _e17 = blurred(b_7, v_6.p.xy);
    float a = (_e7 * _e17.weight);
    const Mixed mixed_1 = ConstructMixed((_e17.color * a), (a).xxxx);
    return mixed_1;
}
