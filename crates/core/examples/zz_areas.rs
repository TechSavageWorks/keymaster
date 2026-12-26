use keymaster_core::{areas::Areas,glam::{DAffine3,DVec3},io,select::Surface};
use rayon::prelude::*;
fn main(){
 let a:Vec<String>=std::env::args().collect();
 let mut m=io::load(a[1].as_ref()).unwrap().remove(0).mesh;
 let z=m.bounds().size().max_element(); if !(20.0..500.0).contains(&z){m=m.transformed(&DAffine3::from_scale(DVec3::splat(150.0/z)));}
 let (m,_)=keymaster_core::repair::repair(m); let s=Surface::new(m); let t=std::time::Instant::now(); let n=Areas::new(&s);
 println!("{} tris size {:.0} {} ms",s.m.t.len(),s.m.bounds().size(),t.elapsed().as_millis());
 let best:Vec<u32>={let d=n.divide(std::env::var("R").map_or(0.4,|v|v.parse().unwrap()));n.patch.iter().map(|&p|d[p as usize]).collect()};
 let up_y=a[2]=="y";
 for v in a[3..].chunks(3){
  let f:Vec<f64>=v[1..].iter().map(|x|x.parse().unwrap()).collect();
  let b=s.m.bounds(); let (c,r)=match std::env::var("AT"){Ok(v)=>{let q:Vec<f64>=v.split(',').map(|x|x.parse().unwrap()).collect();(DVec3::new(q[0],q[1],q[2]),q[3])},_=>(b.center(),b.size().length()*0.42)};
  let far=b.size().length()*2.0;
  let (up,front,rt)=if up_y{(DVec3::Y,DVec3::Z,DVec3::X)}else{(DVec3::Z,-DVec3::Y,DVec3::X)};
  let (y,p)=(f[0].to_radians(),f[1].to_radians());
  let eye=(front*y.cos()+rt*y.sin())*p.cos()+up*p.sin(); let right=up.cross(eye).normalize(); let top=eye.cross(right);
  const W:usize=800;
  let px:Vec<[u8;3]>=(0..W*W).into_par_iter().map(|i|{
   let(u,w)=((i%W)as f64/W as f64*2.0-1.0,1.0-(i/W)as f64/W as f64*2.0);
   let Some(h)=s.pick(c+eye*far+(right*u+top*w)*r,-eye) else{return[24,26,32]};
   let nn=s.m.normal(h.tri); let l=0.3+0.7*nn.dot((eye+top*0.5).normalize()).max(0.0);
   let i=best[h.tri] as f64; let col=[0.0,0.33,0.67].map(|o|0.5+0.45*(std::f64::consts::TAU*(i*0.381966+o)).cos());
   col.map(|c|(c*l*255.0)as u8)}).collect();
  let mut o=format!("P6 {W} {W} 255\n").into_bytes(); o.extend(px.into_iter().flatten()); std::fs::write(&v[0],o).unwrap();
 }
}
