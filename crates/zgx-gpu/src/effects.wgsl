// Layer effects (`Effects::filter_blur`, `Scene::set_mask`): a cached layer's
// texture blurred and masked into its slot of the effect atlas, which then
// composites as an image. A blur runs across into a scratch atlas, then down
// into the effect atlas, masking as it goes; a mask alone is the down pass
// with nothing to blur. Every job is a quad over its slot (and a texel of
// gutter, written transparent) in the target, its parameters per instance:
// `rect`: the quad (target texels); `uv.xy`: the target's size.
// Across, `color`: where the quad's first texel starts in the source
// (texels), the factor the slot is averaged down by, and sigma in slot
// texels. Down, `color.xy`: the source texel under the quad's first texel,
// and `color.w` sigma; `options`: the source texels it may read (x0, y0, x1,
// y1), outside which the source is transparent.
// `fade`: the slot's texels (x0, y0, x1, y1), outside which it is clear.
// `shape`, `border.x` on: the mask texel at the quad's origin and its step
// per slot texel; the content shows by its alpha, and not past its edges.
// `border.yzw`, unless `border.y` is negative: a drop shadow's colour, which
// the output takes, premultiplied by its alpha.
struct Job { @location(0) rect:vec4<f32>, @location(1) uv:vec4<f32>, @location(2) color:vec4<f32>, @location(3) fade:vec4<f32>, @location(4) options:vec4<f32>, @location(5) shape:vec4<f32>, @location(6) border:vec4<f32> }
struct Out { @builtin(position) position:vec4<f32>, @location(0) @interpolate(flat) rect:vec4<f32>, @location(1) @interpolate(flat) color:vec4<f32>, @location(2) @interpolate(flat) fade:vec4<f32>, @location(3) @interpolate(flat) options:vec4<f32>, @location(4) @interpolate(flat) shape:vec4<f32>, @location(5) @interpolate(flat) border:vec4<f32> }
@group(0) @binding(1) var source:texture_2d<f32>;
@group(0) @binding(2) var linear:sampler;
@group(1) @binding(0) var mask:texture_2d<f32>;
@vertex fn vs(job:Job,@builtin(vertex_index) i:u32)->Out {
 let corner=vec2(f32(i&1u),f32(i>>1u));
 let p=(job.rect.xy+corner*job.rect.zw)/job.uv.xy;
 var o:Out; o.position=vec4(p.x*2.-1.,1.-p.y*2.,0.,1.);
 o.rect=job.rect;o.color=job.color;o.fade=job.fade;o.options=job.options;o.shape=job.shape;o.border=job.border;return o;
}
fn inside(v:Out)->bool{return all(v.position.xy>=v.fade.xy)&&all(v.position.xy<v.fade.zw);}
// Reduce (when factor > 1): downsample each factor-wide square of source texels
// once into the job's slot in the effect atlas (bilinear samples on texel
// corners average four at a time). Past the layer's content its texture is
// transparent, as are the clamped edges.
@fragment fn fs_reduce(v:Out)->@location(0) vec4<f32>{
 if !inside(v){return vec4(0.);}
 let f=v.color.z;
 let size=vec2<f32>(textureDimensions(source));
 let center=v.color.xy+(v.position.xy-v.rect.xy)*f;
 let n=clamp(i32(f)/2,1,8);
 let first=center-vec2(f*.5)+vec2(1.);
 var block=vec4(0.);
 for(var y=0;y<n;y++){for(var x=0;x<n;x++){
  block+=textureSampleLevel(source,linear,(first+vec2(f32(2*x),f32(2*y)))/size,0.);
 }}
 return block/f32(n*n);
}
fn in_range(p:vec2<i32>, range:vec4<i32>)->bool{
 return p.x>=range.x&&p.x<range.z&&p.y>=range.y&&p.y<range.w;
}
// Separable 1D Gaussian along `step` (1,0 or 0,1): weights by recurrence
// (q^(i*i), no per-tap exp), adjacent in-range taps merged into one bilinear
// sample, out-of-range texels treated as transparent.
fn blur_1d(v:Out, step:vec2<i32>)->vec4<f32>{
 let s=v.color.w;let r=select(0,clamp(i32(ceil(3.*s)),0,32),s>0.);
 let at=vec2<i32>(floor(v.position.xy-v.rect.xy+v.color.xy));
 let range=vec4<i32>(v.options);
 // Fast out if the fixed axis is completely outside `range`.
 if (step.x!=0&&(at.y<range.y||at.y>=range.w))||(step.y!=0&&(at.x<range.x||at.x>=range.z)){
  return vec4(0.);
 }
 var sum=select(vec4(0.),textureLoad(source,at,0),in_range(at,range));
 var total=1.;
 if r>0{
  let q=exp(-.5/(s*s));let q2=q*q;
  let size=vec2<f32>(textureDimensions(source));
  let center=vec2<f32>(at)+.5;
  let axis=vec2<f32>(step);
  var ratio=q;var w=1.;
  for(var i=1;i<=r;i+=2){
   w*=ratio;ratio*=q2;let wa=w;
   w*=ratio;ratio*=q2;let wb=select(0.,w,i<r);
   let wt=wa+wb;
   let has_b=i<r;
   let off=axis*(f32(i)+wb/wt);
   let p0=at-step*i;let p1=at-step*(i+1);
   if has_b&&in_range(p0,range)&&in_range(p1,range){
    sum+=textureSampleLevel(source,linear,(center-off)/size,0.)*wt;
   }else{
    if in_range(p0,range){sum+=textureLoad(source,p0,0)*wa;}
    if has_b&&in_range(p1,range){sum+=textureLoad(source,p1,0)*wb;}
   }
   let q0=at+step*i;let q1=at+step*(i+1);
   if has_b&&in_range(q0,range)&&in_range(q1,range){
    sum+=textureSampleLevel(source,linear,(center+off)/size,0.)*wt;
   }else{
    if in_range(q0,range){sum+=textureLoad(source,q0,0)*wa;}
    if has_b&&in_range(q1,range){sum+=textureLoad(source,q1,0)*wb;}
   }
   total+=2.*wt;
  }
 }
 return sum/total;
}
// Across: separable horizontal Gaussian into the scratch atlas.
@fragment fn fs_across(v:Out)->@location(0) vec4<f32>{
 if !inside(v){return vec4(0.);}
 return blur_1d(v,vec2(1,0));
}
// Down: separable vertical Gaussian into the effect atlas, then the mask.
@fragment fn fs_down(v:Out)->@location(0) vec4<f32>{
 if !inside(v){return vec4(0.);}
 var color=blur_1d(v,vec2(0,1));
 if v.border.x>.5{
  let m=floor(v.shape.xy+(v.position.xy-v.rect.xy)*v.shape.zw);
  let dims=vec2<f32>(textureDimensions(mask));
  if all(m>=vec2(0.))&&all(m<dims){color*=textureLoad(mask,vec2<i32>(m),0).a;}else{color=vec4(0.);}
 }
 // A drop shadow: its alpha in `border.yzw`'s colour.
 if v.border.y>=0.{color=vec4(v.border.yzw*color.a,color.a);}
 return color;
}
