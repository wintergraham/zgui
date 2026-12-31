struct Job {
    float4 rect : LOC0;
    float4 uv : LOC1;
    float4 color : LOC2;
    float4 fade : LOC3;
    float4 options : LOC4;
    float4 shape : LOC5;
    float4 border : LOC6;
};

struct Out {
    float4 position : SV_Position;
    nointerpolation float4 rect : LOC0;
    nointerpolation float4 color : LOC1;
    nointerpolation float4 fade : LOC2;
    nointerpolation float4 options : LOC3;
    nointerpolation float4 shape : LOC4;
    nointerpolation float4 border : LOC5;
};

Texture2D<float4> source : register(t0);
SamplerState linear_ : register(s0);
Texture2D<float4> mask : register(t1);

struct VertexOutput_vs {
    nointerpolation float4 rect : LOC0;
    nointerpolation float4 color_1 : LOC1;
    nointerpolation float4 fade : LOC2;
    nointerpolation float4 options : LOC3;
    nointerpolation float4 shape : LOC4;
    nointerpolation float4 border : LOC5;
    float4 position : SV_Position;
};

struct FragmentInput_fs_reduce {
    nointerpolation float4 rect_1 : LOC0;
    nointerpolation float4 color_2 : LOC1;
    nointerpolation float4 fade_1 : LOC2;
    nointerpolation float4 options_1 : LOC3;
    nointerpolation float4 shape_1 : LOC4;
    nointerpolation float4 border_1 : LOC5;
    float4 position_1 : SV_Position;
};

struct FragmentInput_fs_across {
    nointerpolation float4 rect_2 : LOC0;
    nointerpolation float4 color_3 : LOC1;
    nointerpolation float4 fade_2 : LOC2;
    nointerpolation float4 options_2 : LOC3;
    nointerpolation float4 shape_2 : LOC4;
    nointerpolation float4 border_2 : LOC5;
    float4 position_2 : SV_Position;
};

struct FragmentInput_fs_down {
    nointerpolation float4 rect_3 : LOC0;
    nointerpolation float4 color_4 : LOC1;
    nointerpolation float4 fade_3 : LOC2;
    nointerpolation float4 options_3 : LOC3;
    nointerpolation float4 shape_3 : LOC4;
    nointerpolation float4 border_3 : LOC5;
    float4 position_3 : SV_Position;
};

bool inside(Out v_3)
{
    bool local_1 = (bool)0;

    if (all((v_3.position.xy >= v_3.fade.xy))) {
        local_1 = all((v_3.position.xy < v_3.fade.zw));
    } else {
        local_1 = false;
    }
    bool _e16 = local_1;
    return _e16;
}

bool in_range(int2 p, int4 range)
{
    bool local_2 = (bool)0;
    bool local_3 = (bool)0;
    bool local_4 = (bool)0;

    if ((p.x >= range.x)) {
        local_2 = (p.x < range.z);
    } else {
        local_2 = false;
    }
    bool _e11 = local_2;
    if (_e11) {
        local_3 = (p.y >= range.y);
    } else {
        local_3 = false;
    }
    bool _e18 = local_3;
    if (_e18) {
        local_4 = (p.y < range.w);
    } else {
        local_4 = false;
    }
    bool _e25 = local_4;
    return _e25;
}

int naga_f2i32(float value) {
    return int(clamp(value, -2147483600.0, 2147483500.0));
}

int2 naga_f2i32(float2 value) {
    return int2(clamp(value, -2147483600.0, 2147483500.0));
}

int4 naga_f2i32(float4 value) {
    return int4(clamp(value, -2147483600.0, 2147483500.0));
}

uint2 NagaDimensions2D(Texture2D<float4> tex)
{
    uint4 ret;
    tex.GetDimensions(0, ret.x, ret.y, ret.z);
    return ret.xy;
}

float4 blur_1d(Out v_4, int2 step_)
{
    bool local_5 = (bool)0;
    bool local_6 = (bool)0;
    bool local_7 = (bool)0;
    bool local_8 = (bool)0;
    bool local_9 = (bool)0;
    float4 sum = (float4)0;
    float total = 1.0;
    float ratio = (float)0;
    float w = 1.0;
    int i_1 = int(1);
    bool local_10 = (bool)0;
    bool local_11 = (bool)0;
    bool local_12 = (bool)0;
    bool local_13 = (bool)0;
    bool local_14 = (bool)0;
    bool local_15 = (bool)0;

    float s = v_4.color.w;
    int r = ((s > 0.0) ? clamp(naga_f2i32(ceil((3.0 * s))), int(0), int(32)) : int(0));
    int2 at = naga_f2i32(floor(((v_4.position.xy - v_4.rect.xy) + v_4.color.xy)));
    int4 range_1 = naga_f2i32(v_4.options);
    if ((step_.x != int(0))) {
        if (!((at.y < range_1.y))) {
            local_6 = (at.y >= range_1.w);
        } else {
            local_6 = true;
        }
        bool _e42 = local_6;
        local_5 = _e42;
    } else {
        local_5 = false;
    }
    bool _e44 = local_5;
    if (!(_e44)) {
        if ((step_.y != int(0))) {
            if (!((at.x < range_1.x))) {
                local_9 = (at.x >= range_1.z);
            } else {
                local_9 = true;
            }
            bool _e63 = local_9;
            local_8 = _e63;
        } else {
            local_8 = false;
        }
        bool _e65 = local_8;
        local_7 = _e65;
    } else {
        local_7 = true;
    }
    bool _e67 = local_7;
    if (_e67) {
        return (0.0).xxxx;
    }
    float4 _e74 = source.Load(int3(at, int(0)));
    const bool _e75 = in_range(at, range_1);
    sum = (_e75 ? _e74 : (0.0).xxxx);
    if ((r > int(0))) {
        float q = exp((-0.5 / (s * s)));
        float q2_ = (q * q);
        float2 size = float2(NagaDimensions2D(source));
        float2 center_ = (float2(at) + (0.5).xx);
        float2 axis = float2(step_);
        ratio = q;
        uint2 loop_bound = uint2(4294967295u, 4294967295u);
        bool loop_init = true;
        while(true) {
            if (all(loop_bound == uint2(0u, 0u))) { break; }
            loop_bound -= uint2(loop_bound.y == 0u, 1u);
            if (!loop_init) {
                int _e220 = i_1;
                i_1 = asint(asuint(_e220) + asuint(int(2)));
            }
            loop_init = false;
            int _e100 = i_1;
            if ((_e100 <= r)) {
            } else {
                break;
            }
            {
                float _e102 = w;
                float _e103 = ratio;
                w = (_e102 * _e103);
                float _e105 = ratio;
                ratio = (_e105 * q2_);
                float wa = w;
                float _e108 = w;
                float _e109 = ratio;
                w = (_e108 * _e109);
                float _e111 = ratio;
                ratio = (_e111 * q2_);
                float _e114 = w;
                int _e115 = i_1;
                float wb = ((_e115 < r) ? _e114 : 0.0);
                float wt = (wa + wb);
                int _e119 = i_1;
                bool has_b = (_e119 < r);
                int _e121 = i_1;
                float2 off = (axis * (float(_e121) + (wb / wt)));
                int _e126 = i_1;
                int2 p0_ = asint(asuint(at) - asuint(asint(asuint(step_) * asuint(_e126))));
                int _e129 = i_1;
                int2 p1_ = asint(asuint(at) - asuint(asint(asuint(step_) * asuint(asint(asuint(_e129) + asuint(int(1)))))));
                if (has_b) {
                    const bool _e136 = in_range(p0_, range_1);
                    local_10 = _e136;
                } else {
                    local_10 = false;
                }
                bool _e138 = local_10;
                if (_e138) {
                    const bool _e141 = in_range(p1_, range_1);
                    local_11 = _e141;
                } else {
                    local_11 = false;
                }
                bool _e143 = local_11;
                if (_e143) {
                    float4 _e144 = sum;
                    float4 _e150 = source.SampleLevel(linear_, ((center_ - off) / size), 0.0);
                    sum = (_e144 + (_e150 * wt));
                } else {
                    const bool _e153 = in_range(p0_, range_1);
                    if (_e153) {
                        float4 _e154 = sum;
                        float4 _e157 = source.Load(int3(p0_, int(0)));
                        sum = (_e154 + (_e157 * wa));
                    }
                    if (has_b) {
                        const bool _e162 = in_range(p1_, range_1);
                        local_12 = _e162;
                    } else {
                        local_12 = false;
                    }
                    bool _e164 = local_12;
                    if (_e164) {
                        float4 _e165 = sum;
                        float4 _e168 = source.Load(int3(p1_, int(0)));
                        sum = (_e165 + (_e168 * wb));
                    }
                }
                int _e171 = i_1;
                int2 q0_ = asint(asuint(at) + asuint(asint(asuint(step_) * asuint(_e171))));
                int _e174 = i_1;
                int2 q1_ = asint(asuint(at) + asuint(asint(asuint(step_) * asuint(asint(asuint(_e174) + asuint(int(1)))))));
                if (has_b) {
                    const bool _e181 = in_range(q0_, range_1);
                    local_13 = _e181;
                } else {
                    local_13 = false;
                }
                bool _e183 = local_13;
                if (_e183) {
                    const bool _e186 = in_range(q1_, range_1);
                    local_14 = _e186;
                } else {
                    local_14 = false;
                }
                bool _e188 = local_14;
                if (_e188) {
                    float4 _e189 = sum;
                    float4 _e195 = source.SampleLevel(linear_, ((center_ + off) / size), 0.0);
                    sum = (_e189 + (_e195 * wt));
                } else {
                    const bool _e198 = in_range(q0_, range_1);
                    if (_e198) {
                        float4 _e199 = sum;
                        float4 _e202 = source.Load(int3(q0_, int(0)));
                        sum = (_e199 + (_e202 * wa));
                    }
                    if (has_b) {
                        const bool _e207 = in_range(q1_, range_1);
                        local_15 = _e207;
                    } else {
                        local_15 = false;
                    }
                    bool _e209 = local_15;
                    if (_e209) {
                        float4 _e210 = sum;
                        float4 _e213 = source.Load(int3(q1_, int(0)));
                        sum = (_e210 + (_e213 * wb));
                    }
                }
                float _e216 = total;
                total = (_e216 + (2.0 * wt));
            }
        }
    }
    float4 _e223 = sum;
    float _e224 = total;
    return (_e223 / (_e224).xxxx);
}

VertexOutput_vs vs(Job job, uint i : SV_VertexID)
{
    Out o = (Out)0;

    float2 corner = float2(float((i & 1u)), float((i >> 1u)));
    float2 p_1 = ((job.rect.xy + (corner * job.rect.zw)) / job.uv.xy);
    o.position = float4(((p_1.x * 2.0) - 1.0), (1.0 - (p_1.y * 2.0)), 0.0, 1.0);
    o.rect = job.rect;
    o.color = job.color;
    o.fade = job.fade;
    o.options = job.options;
    o.shape = job.shape;
    o.border = job.border;
    Out _e45 = o;
    const Out out_ = _e45;
    const VertexOutput_vs out_1 = { out_.rect, out_.color, out_.fade, out_.options, out_.shape, out_.border, out_.position };
    return out_1;
}

int naga_div(int lhs, int rhs) {
    return lhs / (((lhs == int(-2147483647 - 1) & rhs == -1) | (rhs == 0)) ? 1 : rhs);
}

float4 fs_reduce(FragmentInput_fs_reduce fragmentinput_fs_reduce) : SV_Target0
{
    Out v = { fragmentinput_fs_reduce.position_1, fragmentinput_fs_reduce.rect_1, fragmentinput_fs_reduce.color_2, fragmentinput_fs_reduce.fade_1, fragmentinput_fs_reduce.options_1, fragmentinput_fs_reduce.shape_1, fragmentinput_fs_reduce.border_1 };
    float4 block = (0.0).xxxx;
    int y = int(0);
    int x = (int)0;

    const bool _e1 = inside(v);
    if (!(_e1)) {
        return (0.0).xxxx;
    }
    float f = v.color.z;
    float2 size_1 = float2(NagaDimensions2D(source));
    float2 center_1 = (v.color.xy + ((v.position.xy - v.rect.xy) * f));
    int n = clamp(naga_div(naga_f2i32(f), int(2)), int(1), int(8));
    float2 first = ((center_1 - ((f * 0.5)).xx) + (1.0).xx);
    uint2 loop_bound_1 = uint2(4294967295u, 4294967295u);
    bool loop_init_1 = true;
    while(true) {
        if (all(loop_bound_1 == uint2(0u, 0u))) { break; }
        loop_bound_1 -= uint2(loop_bound_1.y == 0u, 1u);
        if (!loop_init_1) {
            int _e64 = y;
            y = asint(asuint(_e64) + asuint(int(1)));
        }
        loop_init_1 = false;
        int _e37 = y;
        if ((_e37 < n)) {
        } else {
            break;
        }
        {
            x = int(0);
            uint2 loop_bound_2 = uint2(4294967295u, 4294967295u);
            bool loop_init_2 = true;
            while(true) {
                if (all(loop_bound_2 == uint2(0u, 0u))) { break; }
                loop_bound_2 -= uint2(loop_bound_2.y == 0u, 1u);
                if (!loop_init_2) {
                    int _e61 = x;
                    x = asint(asuint(_e61) + asuint(int(1)));
                }
                loop_init_2 = false;
                int _e41 = x;
                if ((_e41 < n)) {
                } else {
                    break;
                }
                {
                    float4 _e43 = block;
                    int _e46 = x;
                    int _e50 = y;
                    float4 _e58 = source.SampleLevel(linear_, ((first + float2(float(asint(asuint(int(2)) * asuint(_e46))), float(asint(asuint(int(2)) * asuint(_e50))))) / size_1), 0.0);
                    block = (_e43 + _e58);
                }
            }
        }
    }
    float4 _e66 = block;
    return (_e66 / (float(asint(asuint(n) * asuint(n)))).xxxx);
}

float4 fs_across(FragmentInput_fs_across fragmentinput_fs_across) : SV_Target0
{
    Out v_1 = { fragmentinput_fs_across.position_2, fragmentinput_fs_across.rect_2, fragmentinput_fs_across.color_3, fragmentinput_fs_across.fade_2, fragmentinput_fs_across.options_2, fragmentinput_fs_across.shape_2, fragmentinput_fs_across.border_2 };
    const bool _e1 = inside(v_1);
    if (!(_e1)) {
        return (0.0).xxxx;
    }
    const float4 _e8 = blur_1d(v_1, int2(int(1), int(0)));
    return _e8;
}

float4 fs_down(FragmentInput_fs_down fragmentinput_fs_down) : SV_Target0
{
    Out v_2 = { fragmentinput_fs_down.position_3, fragmentinput_fs_down.rect_3, fragmentinput_fs_down.color_4, fragmentinput_fs_down.fade_3, fragmentinput_fs_down.options_3, fragmentinput_fs_down.shape_3, fragmentinput_fs_down.border_3 };
    float4 color = (float4)0;
    bool local = (bool)0;

    const bool _e1 = inside(v_2);
    if (!(_e1)) {
        return (0.0).xxxx;
    }
    const float4 _e8 = blur_1d(v_2, int2(int(0), int(1)));
    color = _e8;
    if ((v_2.border.x > 0.5)) {
        float2 m = floor((v_2.shape.xy + ((v_2.position.xy - v_2.rect.xy) * v_2.shape.zw)));
        float2 dims = float2(NagaDimensions2D(mask));
        if (all((m >= (0.0).xx))) {
            local = all((m < dims));
        } else {
            local = false;
        }
        bool _e38 = local;
        if (_e38) {
            float4 _e39 = color;
            float4 _e43 = mask.Load(int3(naga_f2i32(m), int(0)));
            color = (_e39 * _e43.w);
        } else {
            color = (0.0).xxxx;
        }
    }
    if ((v_2.border.y >= 0.0)) {
        float _e55 = color.w;
        float _e58 = color.w;
        color = float4((v_2.border.yzw * _e55), _e58);
    }
    float4 _e60 = color;
    return _e60;
}
