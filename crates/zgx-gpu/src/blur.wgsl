// Backdrop filters, a batch at a time. A filter's area (its visible pixels:
// x0, y0, x1, y1) is blurred at one or more levels, each a slot of a shared
// atlas holding the area, or the part of it the level serves, averaged down
// by a power of two and blurred separably at that size: each sigma blurs
// where it spans 1.5 to 3 texels (more past an eighth of the size), so a
// wide blur costs about what a narrow one does; that coarse a grid loses no
// detail such a wide Gaussian keeps.
// With an edge fade, sigma ramps from 0 at the bounds' edges to full `fade`
// px inside them, quadratically (as `fade_edges` fades content), so the blur
// sets in gently: levels halve sigma down to 2 px, and each pixel blends
// the two levels around its own sigma (below the last, the backdrop as it
// is), a progressive blur rather than the sharp backdrop crossfaded into a
// blurred one.
// Like CSS backdrop filters, samples never leave the area (mirrored at its
// edges): content outside a frosted panel does not bleed into its edge, and
// changes there never make it re-blur. `shape`: corner radii (top-left,
// top-right, bottom-right, bottom-left); a rounded panel blurs only inside
// its curve, antialiased over one pixel.
<<<<<<< HEAD
// `effect`: opacity, top allocated level's sigma, full sigma (px), and the last
// level's sigma (0 for uniform blur). `ramp`: mode 0 holds per-side inward fade
// widths (top, right, bottom, left in px; 0 keeps an edge full); mode 1 holds
// directional `(nx, ny, c, 0)` where `t = clamp(dot(p, ramp.xy) + ramp.z, 0, 1)`.
// `slots`: the first level's slot, the number of levels, the slot holding the
// area's original pixels (where mixed over a copy), and the ramp mode (0 or 1).
struct Blur { bounds:vec4<f32>, effect:vec4<f32>, area:vec4<f32>, shape:vec4<f32>, ramp:vec4<f32>, slots:vec4<u32> }
||||||| d919995ea
// `effect`: opacity, fade, sigma (px), and the last level's sigma. `slots`:
// the first level's slot, the number of levels, and the slot holding the
// area's original pixels (where mixed over a copy).
struct Blur { bounds:vec4<f32>, effect:vec4<f32>, area:vec4<f32>, shape:vec4<f32>, slots:vec4<u32> }
=======
// `round0`, `radii0`, `round1`, `radii1`: the rounded clips around it, as a
// box (x, y, width, height; negative width, none) and its radii, in px: they cut
// it along their curves, as they cut what's painted.
// `effect`: opacity, fade, sigma (px), and the last level's sigma. `slots`:
// the first level's slot, the number of levels, and the slot holding the
// area's original pixels (where mixed over a copy).
struct Blur { bounds:vec4<f32>, effect:vec4<f32>, area:vec4<f32>, shape:vec4<f32>, slots:vec4<u32>, round0:vec4<f32>, radii0:vec4<f32>, round1:vec4<f32>, radii1:vec4<f32> }
>>>>>>> v0.4.1
// `atlas`: the slot's texels (x, y, width, height); `region`: the target
// pixel its first texel starts at, its factor, and its sigma in texels;
// `owner.x`: its filter.
struct Slot { atlas:vec4<f32>, region:vec4<f32>, owner:vec4<u32> }
@group(0) @binding(0) var source:texture_2d<f32>;
@group(0) @binding(1) var original:texture_2d<f32>;
@group(0) @binding(2) var<storage, read> blurs:array<Blur>;
@group(0) @binding(3) var<storage, read> slots:array<Slot>;
@group(0) @binding(4) var linear:sampler;
// A full-target triangle, scissored to a slot or an output; the instance
// picks the slot (filter passes) or the filter (drawing back).
struct Vertex { @builtin(position) p:vec4<f32>, @location(0) @interpolate(flat) index:u32 }
@vertex fn vs(@builtin(vertex_index) i:u32, @builtin(instance_index) index:u32)->Vertex{
 let p=vec2(f32((i<<1u)&2u),f32(i&2u))*2.-1.;return Vertex(vec4(p,0.,1.),index);
}
// Sigma at target pixel `p`.
fn sigma(b:Blur, p:vec2<f32>)->f32{
 if b.slots.w==1u{
  let t=clamp(dot(p,b.ramp.xy)+b.ramp.z,0.,1.);
  return b.effect.z*t*t;
 }
 let r=b.ramp;
 if all(r<=vec4(0.)){return b.effect.z;}
 let hi=b.bounds.xy+b.bounds.zw;
 var t=1.;
 if r.x>0.{t=min(t,clamp((p.y-b.bounds.y)/r.x,0.,1.));}
 if r.y>0.{t=min(t,clamp((hi.x-p.x)/r.y,0.,1.));}
 if r.z>0.{t=min(t,clamp((hi.y-p.y)/r.z,0.,1.));}
 if r.w>0.{t=min(t,clamp((p.x-b.bounds.x)/r.w,0.,1.));}
 return b.effect.z*t*t;
}
// Each texel: the mean of the area pixels in its factor-wide square, every
// area pixel read once; bilinear samples between pixels average four at a
// time. At factor 1, a copy.
// A reduce's bilinear sample of the 2x2 texels at `start` + (x, y).
fn tap(start:vec2<i32>, x:i32, y:i32, size:vec2<f32>)->vec4<f32>{
 return textureSampleLevel(source,linear,(vec2<f32>(start+vec2(x,y))+1.)/size,0.);
}
// A slot reaches as far past the area as its taps do; there, and where the
// area ends inside a square, its pixels are the area's mirrored at its edges
// (as Chrome mirrors a backdrop), so the blur's edge is the area's, not a
// texel's.
fn mirrored(x:vec2<i32>, lo:vec2<i32>, hi:vec2<i32>)->vec2<i32>{
 let m=select(x,2*lo-1-x,x<lo);return clamp(select(m,2*hi-1-m,m>=hi),lo,hi-1);
}
@fragment fn fs_reduce(v:Vertex)->@location(0) vec4<f32>{
 // Factors are 1 to 8 (`plan_blur`): held there, so no record can make a
 // loop run long enough to hang the GPU.
 let s=slots[v.index];let b=blurs[s.owner.x];let f=clamp(i32(s.region.z),1,8);
 let start=vec2<i32>(s.region.xy)+(vec2<i32>(v.p.xy)-vec2<i32>(s.atlas.xy))*f;
 let lo=vec2<i32>(b.area.xy);let hi=vec2<i32>(b.area.zw);
 var sum=vec4(0.);
<<<<<<< HEAD
 if f>1&&all(end-start==vec2(f)){
  let inv_size=1./vec2<f32>(textureDimensions(source));
  for(var y=0;y<f;y+=2){for(var x=0;x<f;x+=2){
   sum+=textureSampleLevel(source,linear,(vec2<f32>(start+vec2(x,y))+1.)*inv_size,0.);
  }}
||||||| d919995ea
 if f>1&&all(end-start==vec2(f)){
  let size=vec2<f32>(textureDimensions(source));
  for(var y=0;y<f;y+=2){for(var x=0;x<f;x+=2){
   sum+=textureSampleLevel(source,linear,(vec2<f32>(start+vec2(x,y))+1.)/size,0.);
  }}
=======
 if f>1&&all(start>=lo)&&all(start+vec2(f)<=hi){
  let size=vec2<f32>(textureDimensions(source));
  // Each factor's taps written out (a loop of a count known only at run
  // time kept each waiting on the last).
  switch f {
   case 2 { sum+=tap(start,0,0,size); }
   case 4 { sum+=tap(start,0,0,size);sum+=tap(start,2,0,size);sum+=tap(start,0,2,size);sum+=tap(start,2,2,size); }
   // Its four 4x4 squares' sums, from `fs_reduce4` (in `original`).
   case 8 { let m=2*vec2<i32>(v.p.xy);sum+=textureLoad(original,m,0);sum+=textureLoad(original,m+vec2(1,0),0);sum+=textureLoad(original,m+vec2(0,1),0);sum+=textureLoad(original,m+vec2(1,1),0); }
   default { for(var y=0;y<f;y+=2){for(var x=0;x<f;x+=2){sum+=tap(start,x,y,size);}} }
  }
>>>>>>> v0.4.1
  return sum*4./f32(f*f);
 }
 for(var y=0;y<f;y++){for(var x=0;x<f;x++){sum+=textureLoad(source,mirrored(start+vec2(x,y),lo,hi),0);}}
 return sum/f32(f*f);
}
// A factor-8 reduce's first half, into the halves texture (rgba16f, as the
// atlas) at twice the slot's place: each texel the sum of a 4x4 square's four
// taps, for `fs_reduce` to add four of. Sixteen taps in flight in one shader
// held so many registers that Metal's driver kept 32 MB of scratch while it
// drew, and half as many threads waited on twice as many samples each. (An
// rgba32f target, exact sums, opens an 8 MB block of its own on Metal.)
@fragment fn fs_reduce4(v:Vertex)->@location(0) vec4<f32>{
 let s=slots[v.index];
 let start=vec2<i32>(s.region.xy)+(vec2<i32>(v.p.xy)-2*vec2<i32>(s.atlas.xy))*4;
 let size=vec2<f32>(textureDimensions(source));
 var sum=vec4(0.);
 sum+=tap(start,0,0,size);sum+=tap(start,2,0,size);sum+=tap(start,0,2,size);sum+=tap(start,2,2,size);
 return sum;
}
// Texel `x` of `n`, mirrored at the edges (then held there, if the taps
// reach past a whole mirror image of a tiny slot).
fn mirror(x:i32, n:i32)->i32{
 let m=select(x,-1-x,x<0);return clamp(select(m,2*n-1-m,m>=n),0,n-1);
}
// One separable half in a slot: Gaussian weights by recurrence, q^(i*i),
// adjacent taps merged into one bilinear sample where both lie inside it.
fn along(v:Vertex, step:vec2<i32>)->vec4<f32>{
 let s=slots[v.index];let o=vec2<i32>(s.atlas.xy);let n=vec2<i32>(s.atlas.zw);
 let l=vec2<i32>(v.p.xy)-o;let st=s.region.w;
 // Sigma is at most 8 texels (24 taps a side): held at 32.
 let r=clamp(i32(ceil(3.*st)),0,32);let q=exp(-.5/(st*st));let q2=q*q;
 let at=dot(l,step);let extent=dot(n,step);
 let inv_size=1./vec2<f32>(textureDimensions(source));
 let axis_uv=vec2<f32>(step)*inv_size;
 let center=(vec2<f32>(o+l)+.5)*inv_size;
 let across=o+l-step*at;
 var ratio=q;var w=1.;var sum=textureLoad(source,o+l,0);var total=1.;
 for(var i=1;i<=r;i+=2){
  w*=ratio;ratio*=q2;let wa=w;
  w*=ratio;ratio*=q2;let wb=select(0.,w,i<r);
  let wab=wa+wb;
  if at-i-1>=0&&at+i+1<extent{
   let offset=axis_uv*(f32(i)+wb/wab);
   sum+=(textureSampleLevel(source,linear,center-offset,0.)+textureSampleLevel(source,linear,center+offset,0.))*wab;
  }else{
   for(var k=0;k<2;k++){
    let j=i+k;let a=mirror(at-j,extent);let c=mirror(at+j,extent);
    sum+=(textureLoad(source,across+step*a,0)+textureLoad(source,across+step*c,0))*select(wa,wb,k==1);
   }
  }
  total+=2.*wab;
 }
 return sum/total;
}
// Horizontal blur straight from `original` (the target) for factor-1 slots,
// skipping `fs_reduce` and sampling 4 B/px instead of 8 B/px.
fn across_direct(s:Slot, l:vec2<i32>)->vec4<f32>{
 let o=vec2<i32>(s.region.xy);let extent=i32(s.atlas.z);let st=s.region.w;
 let r=clamp(i32(ceil(3.*st)),0,32);let q=exp(-.5/(st*st));let q2=q*q;
 let inv_size=1./vec2<f32>(textureDimensions(original));
 let row=o.y+l.y;let center=(vec2<f32>(f32(o.x+l.x),f32(row))+.5)*inv_size;
 var ratio=q;var w=1.;var sum=textureLoad(original,vec2(o.x+l.x,row),0);var total=1.;
 for(var i=1;i<=r;i+=2){
  w*=ratio;ratio*=q2;let wa=w;
  w*=ratio;ratio*=q2;let wb=select(0.,w,i<r);
  let wab=wa+wb;
  if l.x-i-1>=0&&l.x+i+1<extent{
   let dx=(f32(i)+wb/wab)*inv_size.x;
   sum+=(textureSampleLevel(original,linear,vec2(center.x-dx,center.y),0.)+textureSampleLevel(original,linear,vec2(center.x+dx,center.y),0.))*wab;
  }else{
   for(var k=0;k<2;k++){
    let j=i+k;let a=mirror(l.x-j,extent);let c=mirror(l.x+j,extent);
    sum+=(textureLoad(original,vec2(o.x+a,row),0)+textureLoad(original,vec2(o.x+c,row),0))*select(wa,wb,k==1);
   }
  }
  total+=2.*wab;
 }
 return sum/total;
}
@fragment fn fs_across(v:Vertex)->@location(0) vec4<f32>{
 let s=slots[v.index];
 if s.region.z<=1.5{return across_direct(s,vec2<i32>(v.p.xy)-vec2<i32>(s.atlas.xy));}
 return along(v,vec2(1,0));
}
@fragment fn fs_down(v:Vertex)->@location(0) vec4<f32>{return along(v,vec2(0,1));}
fn coverage(b:Blur, p:vec2<f32>)->f32{
 let half=b.bounds.zw*.5;let q=p-b.bounds.xy-half;
 let r=select(select(b.shape.w,b.shape.z,q.x>0.),select(b.shape.x,b.shape.y,q.x>0.),q.y<0.);
 if r<=0.{return 1.;}
 let d=abs(q)-half+vec2(r);let sdf=length(max(d,vec2(0.)))+min(max(d.x,d.y),0.)-r;
 return clamp(.5-sdf,0.,1.);
}
// How much of the blur replaces the original at `p`.
// How much of pixel `p` a rounded clip (x, y, width, height, and radii) keeps.
fn kept(box:vec4<f32>, radii:vec4<f32>, p:vec2<f32>)->f32{
 if box.z<0.{return 1.;}
 let half_size=box.zw*.5;let q=p-box.xy-half_size;
 let radius=select(select(radii.w,radii.z,q.x>0.),select(radii.x,radii.y,q.x>0.),q.y<0.);
 let d=abs(q)-half_size+vec2(radius);
 return clamp(.5-(length(max(d,vec2(0.)))+min(max(d.x,d.y),0.)-radius),0.,1.);
}
fn amount(b:Blur, p:vec2<f32>)->f32{return b.effect.x*coverage(b,p)*kept(b.round0,b.radii0,p)*kept(b.round1,b.radii1,p);}
// Level `k` at `p`, sampled up bilinearly inside its slot.
fn level(b:Blur, k:u32, p:vec2<f32>, inv_size:vec2<f32>)->vec4<f32>{
 let s=slots[b.slots.x+k];
 let t=clamp((p-s.region.xy)/s.region.z-vec2(.5),vec2(0.),s.atlas.zw-vec2(1.));
 return textureSampleLevel(source,linear,(s.atlas.xy+t+.5)*inv_size,0.);
}
// The blur at `p`, and how much of it replaces the backdrop: between levels
// an octave apart, blended by where sigma falls; below the last level, that
// level faded into the backdrop.
struct Blend { color:vec4<f32>, weight:f32 }
fn blurred(b:Blur, p:vec2<f32>)->Blend{
 let n=b.slots.y;
 let inv_size=1./vec2<f32>(textureDimensions(source));
 if b.effect.w<=0.{return Blend(level(b,0u,p,inv_size),1.);}
 let s=sigma(b,p);
 if s<=0.{return Blend(vec4(0.),0.);}
 if s>=b.effect.y{return Blend(level(b,0u,p,inv_size),1.);}
 if s<=b.effect.w{return Blend(level(b,n-1u,p,inv_size),s/b.effect.w);}
 let octave=log2(b.effect.y/s);let k=u32(min(floor(octave),f32(n-2u)));
 return Blend(mix(level(b,k,p,inv_size),level(b,k+1u,p,inv_size),clamp(octave-f32(k),0.,1.)),1.);
}
// Without dual-source blending: the area's pixels as they were, from their slot.
fn composite(b:Blur, p:vec4<f32>)->vec4<f32>{
 let s=slots[b.slots.z];
 let before=textureLoad(original,vec2<i32>(s.atlas.xy)+vec2<i32>(p.xy-s.region.xy),0);
 let a0=amount(b,p.xy);
 if a0<=0.{return before;}
 let blend=blurred(b,p.xy);
 return mix(before,blend.color,a0*blend.weight);
}
@fragment fn fs(v:Vertex)->@location(0) vec4<f32>{return composite(blurs[v.index],v.p);}
// Drawn at presentation: the retained target and the drawable.
struct Both { @location(0) retained:vec4<f32>, @location(1) drawable:vec4<f32> }
@fragment fn fs_both(v:Vertex)->Both{
 let color=composite(blurs[v.index],v.p);return Both(color,color);
}
