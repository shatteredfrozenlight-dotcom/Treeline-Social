//! 256 short, distinct nature words used to render key fingerprints as
//! "check-words" people can read aloud to each other. One word per byte.

pub(crate) const WORDS: [&str; 256] = [
    "alder", "amber", "anchor", "antler", "arbor", "arctic", "aspen", "aurora",
    "badger", "balsam", "basin", "beacon", "beaver", "berry", "birch", "bison",
    "bluff", "boulder", "bramble", "breeze", "brook", "burrow", "cabin", "cairn",
    "canoe", "canyon", "caribou", "cedar", "chalk", "channel", "chickadee", "cinder",
    "cliff", "clover", "coast", "cobalt", "comet", "copper", "coral", "cottage",
    "cougar", "coyote", "crane", "creek", "crest", "crow", "current", "cypress",
    "dawn", "delta", "dew", "dune", "dusk", "eagle", "echo", "eddy",
    "elk", "ember", "estuary", "falcon", "fern", "ferry", "fiddle", "field",
    "finch", "fir", "fjord", "flint", "fog", "forest", "fox", "frost",
    "garnet", "geyser", "glacier", "glade", "granite", "grouse", "gull", "harbor",
    "harvest", "hawk", "hazel", "heath", "hemlock", "heron", "hickory", "hollow",
    "horizon", "husky", "iceberg", "inlet", "iris", "island", "ivy", "jasper",
    "juniper", "kayak", "kestrel", "kettle", "lagoon", "lake", "lantern", "larch",
    "lark", "ledge", "lichen", "lily", "lodge", "loon", "lynx", "maple",
    "marble", "marsh", "meadow", "mesa", "mink", "mist", "moose", "moss",
    "moth", "mountain", "muskeg", "needle", "nest", "north", "oak", "ocean",
    "orchard", "osprey", "otter", "owl", "paddle", "pebble", "pelican", "pine",
    "plover", "pond", "poplar", "prairie", "puffin", "quail", "quarry", "quartz",
    "rain", "rapids", "raven", "reed", "ridge", "river", "robin", "rock",
    "rowan", "sage", "salmon", "sand", "sapling", "sequoia", "shale", "shore",
    "sierra", "silver", "slate", "sleet", "snow", "sorrel", "sparrow", "spruce",
    "squall", "stone", "storm", "stream", "summit", "sunrise", "swallow", "swan",
    "tamarack", "thistle", "thrush", "thunder", "tide", "timber", "trail", "trout",
    "tundra", "twig", "valley", "vapor", "violet", "vole", "walnut", "warbler",
    "water", "wave", "willow", "wind", "winter", "wolf", "wren", "yarrow",
    "yew", "acorn", "bay", "bark", "blossom", "bough", "canopy", "cascade",
    "clay", "cloud", "cove", "dove", "driftwood", "elm", "feather", "glen",
    "gorge", "grove", "hail", "hare", "hill", "lupine", "magpie", "marten",
    "meteor", "moon", "narrows", "orca", "peak", "pika", "plume", "rush",
    "seal", "shell", "skunk", "sky", "spring", "star", "sumac", "swift",
    "tern", "thaw", "toad", "vale", "wapiti", "weasel", "whale", "wild",
    "wolverine", "woods", "zephyr", "basalt", "bobcat", "cricket", "fawn", "gale",
];

#[cfg(test)]
mod tests {
    use super::WORDS;
    use std::collections::HashSet;

    #[test]
    fn words_are_unique() {
        let set: HashSet<_> = WORDS.iter().collect();
        assert_eq!(set.len(), 256);
    }
}
