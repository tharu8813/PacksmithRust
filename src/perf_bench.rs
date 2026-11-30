//! Diagnostic microbenchmarks. No wall-clock pass/fail threshold on shared CI.
use std::{hint::black_box,time::Instant};
const SAMPLES:usize=7;
fn sample(iterations:usize,work:&mut impl FnMut())->u64{
    let start=Instant::now();
    for _ in 0..iterations{work();}
    start.elapsed().as_nanos().min(u64::MAX as u128)as u64
}
pub(crate) fn compare(name:&str,iterations:usize,mut baseline:impl FnMut(),mut optimized:impl FnMut()){
    assert!(iterations>0);
    // Warm up both paths, then alternate ordering to reduce systematic bias.
    baseline();optimized();
    let mut a=Vec::with_capacity(SAMPLES);let mut b=Vec::with_capacity(SAMPLES);
    for i in 0..SAMPLES{
        if i%2==0{a.push(sample(iterations,&mut baseline));b.push(sample(iterations,&mut optimized));}
        else{b.push(sample(iterations,&mut optimized));a.push(sample(iterations,&mut baseline));}
    }
    a.sort_unstable();b.sort_unstable();
    let report=serde_json::json!({
        "schema_version":1,"benchmark":name,"profile":if cfg!(debug_assertions){"debug"}else{"release"},
        "os":std::env::consts::OS,"arch":std::env::consts::ARCH,
        "iterations_per_sample":iterations,"samples":SAMPLES,
        "baseline_median_ns":a[SAMPLES/2],"optimized_median_ns":b[SAMPLES/2],
        "baseline_min_ns":a[0],"optimized_min_ns":b[0],
        "baseline_max_ns":a[SAMPLES-1],"optimized_max_ns":b[SAMPLES-1]
    });
    println!("PACKSMITH_PERF {}",black_box(report));
}
