use df::tract::*; use ndarray::*; use std::time::Instant;
fn main(){
 let a:Vec<String>=std::env::args().collect();
 let mut r=hound::WavReader::open(&a[1]).unwrap(); let sp=r.spec(); println!("{:?}",sp);
 let x:Vec<f32>=if sp.sample_format==hound::SampleFormat::Float{r.samples::<f32>().map(|s|s.unwrap()).collect()}else{r.samples::<i32>().map(|s|s.unwrap() as f32/(1i64<<(sp.bits_per_sample-1)) as f32).collect()};
 let x:Vec<f32>=x.chunks(sp.channels as usize).map(|c|c[0]).collect();
 let t=Instant::now(); let mut m=DfTract::new(DfParams::default(),&{let g=|i:usize,d:f32|a.get(i).and_then(|v|v.parse().ok()).unwrap_or(d);let mut p=RuntimeParams::default().with_thresholds(g(3,-10.),g(4,30.),g(5,20.)).with_atten_lim(g(6,100.));if g(7,0.)>0.{p=p.with_post_filter(g(7,0.))};p}).unwrap();
 println!("init {:?} lookahead {} fft {} hop {}",t.elapsed(),m.lookahead,m.fft_size,m.hop_size);
 let mut out=vec![]; let mut ts=vec![];
 for c in x.chunks_exact(480){let i=Array2::from_shape_vec((1,480),c.to_vec()).unwrap();let mut o=Array2::zeros((1,480));
  let t=Instant::now(); m.process(i.view(),o.view_mut()).unwrap(); ts.push(t.elapsed().as_secs_f64()*1e3); out.extend(o.iter().copied());}
 ts.sort_by(|a,b|a.total_cmp(b)); println!("DFN3 ms/frame mean {:.3} p50 {:.3} p99 {:.3}",ts.iter().sum::<f64>()/ts.len() as f64,ts[ts.len()/2],ts[ts.len()*99/100]);
 let mut w=hound::WavWriter::create(format!("{}_dfn.wav",a[2]),hound::WavSpec{channels:1,sample_rate:48000,bits_per_sample:32,sample_format:hound::SampleFormat::Float}).unwrap(); for s in out{w.write_sample(s).unwrap()}
 let mut n=nnnoiseless::DenoiseState::new(); let mut w=hound::WavWriter::create(format!("{}_rnn.wav",a[2]),hound::WavSpec{channels:1,sample_rate:48000,bits_per_sample:32,sample_format:hound::SampleFormat::Float}).unwrap();
 let t=Instant::now(); let mut k=0; for c in x.chunks_exact(480){let i:Vec<f32>=c.iter().map(|v|v*32768.).collect();let mut o=[0f32;480];n.process_frame(&mut o,&i);k+=1;for s in o{w.write_sample(s/32768.).unwrap()}} println!("RNN ms/frame {:.3}",t.elapsed().as_secs_f64()*1e3/k as f64);
}
