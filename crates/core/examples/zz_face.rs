// zz_face <model> <mask file | ray:ox,oy,oz,dx,dy,dz,level[;...]> <out> <smooth> [flat]
use keymaster_core::{cut,glam::{DAffine3,DVec3},io,recess::*,repair::repair,seat::seat,select::Surface,mesh::TriMesh,bvh::Bvh};
use rayon::prelude::*;
fn main(){
 let a:Vec<String>=std::env::args().collect();
 let mut m=io::load(a[1].as_ref()).unwrap().remove(0).mesh; let z=m.bounds().size().max_element(); if !(20.0..500.0).contains(&z){m=m.transformed(&DAffine3::from_scale(DVec3::splat(150.0/z)));}
 let m=if m.health().closed(){m}else{repair(m).0}; let s=Surface::new(m); let mut on=vec![false;s.m.t.len()];
 if let Some(r)=a[2].strip_prefix("ray:"){ for q in r.split(';'){ let q:Vec<f64>=q.split(',').map(|x|x.parse().unwrap()).collect(); let ar=s.areas(); let d=ar.divide(q[6]);
   let h=s.pick(DVec3::new(q[0],q[1],q[2]),DVec3::new(q[3],q[4],q[5]).normalize()).expect("miss"); let id=d[ar.patch[h.tri] as usize]; for t in 0..on.len(){ if d[ar.patch[t] as usize]==id {on[t]=true} } } }
 else { for t in std::fs::read_to_string(&a[2]).unwrap().split(' '){on[t.parse::<usize>().unwrap()]=true;} }
 let rounds:usize=a[4].parse().unwrap(); println!("{} painted",on.iter().filter(|x|**x).count());
 // edges of the paint
 let mut edges=vec![]; for t in 0..on.len(){ for k in 0..3{ let o=s.nb[t][k]; if on[t]&&o!=u32::MAX&&!on[o as usize]{edges.push((s.m.v[s.m.t[t][k] as usize],s.m.v[s.m.t[t][(k+1)%3] as usize]));} } }
 let rounds:usize=a[4].parse().unwrap(); let full=on.clone(); let mut on=on; let f=s.held(&mut on,rounds<2); let u=f.as_ref().map_or(&s,|f|&f.0);
 let t0=std::time::Instant::now();
 let fld=u.seam_moved(&on,rounds,0.0);
 let rings=cut::rings(&u.m,&u.nb,&fld);
 let seg=|p:DVec3,(a,b):(DVec3,DVec3)|{let d=b-a;let t=((p-a).dot(d)/d.length_squared().max(1e-300)).clamp(0.0,1.0);p.distance(a+d*t)};
 let mut far:Vec<f64>=vec![]; for r in &rings{ let n=r.p.len(); for i in 0..n{ let (a,b)=(r.p[i],r.p[(i+1)%n]); let k=((a.distance(b)/0.1).ceil() as usize).max(1); for j in 0..k{ let p=a.lerp(b,j as f64/k as f64); far.push(edges.iter().map(|e|seg(p,*e)).fold(1e9,f64::min)); } } }
 far.sort_by(f64::total_cmp); if !far.is_empty(){println!("rings {:?} off the paint: mean {:.3} p95 {:.3} max {:.3}",rings.iter().map(|r|(r.length*10.0).round()/10.0).collect::<Vec<_>>(),far.iter().sum::<f64>()/far.len() as f64,far[far.len()*95/100],far[far.len()-1]);}
 let level=rings.first().and_then(|r|keymaster_core::parts::level(u,&r.p,&on)); println!("level {:?}",level.map(|l|l.1));
 let (mut p,_)=match cut::cut_painted(u,&fld){Ok(x)=>x,Err(e)=>{println!("{e}");return}};
  seat(&mut p); if std::env::var("NOREC").is_err(){ recess(&mut p,&u.m,&u.tree,&Recess{depth:1.2,gap:0.1,wall:0.8}); }
 println!("{} ms, faces {} parts {:?} recess {:?} warnings {:?}",t0.elapsed().as_millis(),p.faces.len(),p.parts.iter().map(|m|((m.volume()*10.0).round()/10.0,m.health().closed())).collect::<Vec<_>>(),p.faces.iter().map(|f|f.fill.is_some()).collect::<Vec<_>>(),p.warnings);
 let caps:Vec<TriMesh>=p.faces.iter().map(|f|f.skin.clone()).collect();
 let Some(big)=(0..p.faces.len()).max_by(|a,b|{let g=|i:usize|(0..caps[i].t.len()).map(|t|caps[i].cross(t).length()).sum::<f64>();g(*a).total_cmp(&g(*b))}) else{return};
 let _=full;
 let fc=&p.faces[big]; let n=fc.frame.n; let o=fc.frame.o; let r=caps[big].bounds().size().length()*0.62;
 let w=620usize; let mut files=vec![];
 for (k,part,look) in [(0,fc.a,n),(1,fc.b,-n)]{ let m=&p.parts[part]; let tree=Bvh::new(m); let cap:Vec<bool>=vec![]; let _=cap;
  let ct=Bvh::new(&p.faces[big].skin); let skin=&p.faces[big].skin;
  for (v,(yaw,pitch)) in [(0.5f64,0.9f64),(2.6,0.75),(4.7,0.7)].into_iter().enumerate(){
   let x=look.any_orthonormal_vector(); let y=look.cross(x);
   let eye=(x*yaw.cos()+y*yaw.sin())*pitch.cos()+look*pitch.sin(); let up0=if eye.z.abs()>0.95{DVec3::Y}else{DVec3::Z}; let right=up0.cross(eye).normalize(); let top=eye.cross(right);
   let px:Vec<[u8;3]>=(0..w*w).into_par_iter().map(|i|{ let(a,b)=((i%w)as f64/w as f64*2.0-1.0,1.0-(i/w)as f64/w as f64*2.0);
    let from=o+eye*r*6.0+(right*a+top*b)*r; 
    let mut from2=from; if let Some(h)=tree.ray(m,from2,-eye,0.0,1e9){ let _=&mut from2; let nn=m.normal(h.tri); let l=0.25+0.75*nn.dot((eye+top*0.6+right*0.3).normalize()).max(0.0); let near=ct.nearest(skin,h.p).is_some_and(|q|q.p.distance(h.p)<0.16&&skin.normal(q.tri).dot(nn).abs()>0.8); let c=if near{[0.45,0.75,1.0]}else{[0.85,0.82,0.75]}; c.map(|c:f64|(c*l*255.0) as u8)} else {[24,26,32]} }).collect();
   let mut o=format!("P6 {w} {w} 255\n").into_bytes(); o.extend(px.into_iter().flatten()); let f=format!("{}{k}{v}.ppm",a[3]); std::fs::write(&f,o).unwrap(); files.push(f);
  }}
 // contact sheet 3x2
 let mut sheet=vec![0u8;w*3*w*2*3]; for (i,f) in files.iter().enumerate(){ let b=std::fs::read(f).unwrap(); let b=&b[b.len()-w*w*3..]; for y in 0..w{ let at=((i/3*w+y)*w*3+(i%3)*w)*3; sheet[at..at+w*3].copy_from_slice(&b[y*w*3..(y+1)*w*3]); } std::fs::remove_file(f).unwrap(); }
 let mut o=format!("P6 {} {} 255\n",w*3,w*2).into_bytes(); o.extend(sheet); std::fs::write(format!("{}.ppm",a[3]),o).unwrap();
}
