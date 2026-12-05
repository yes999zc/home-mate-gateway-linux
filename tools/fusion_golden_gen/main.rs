// Prints the Dot2 mixer digests of main (as compiled) for every shared
// scenario. Run through tools/fusion_golden_gen/gen.sh, which supplies
// `fusion_main.rs` (the verbatim extract) next to this file.
#[path = "fusion_main.rs"]
mod fusion_main;
#[path = "fusion_golden_scenarios.rs"]
mod golden_scenarios;

impl golden_scenarios::Fuse for fusion_main::ArrayMixer {
    fn fuse(&mut self, chans: &[&[i16]], out: &mut [i16]) {
        self.process(chans, out);
    }
    fn clipped(&self) -> u64 {
        self.clipped
    }
}

fn main() {
    println!(
        "# frozen by tools/fusion_golden_gen/gen.sh from main@56b8aa4035f3 fusion.rs lines 15-119; do not edit"
    );
    for scenario in golden_scenarios::scenarios() {
        for (cadence, lens) in golden_scenarios::cadences() {
            let run = golden_scenarios::run(
                &mut fusion_main::ArrayMixer::new(),
                &scenario,
                &lens,
            );
            println!("{}", golden_scenarios::line(scenario.name, cadence, &run));
        }
    }
}
