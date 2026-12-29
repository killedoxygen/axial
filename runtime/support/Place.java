package axial.runtime;

/**
 * What the noises of the world gave for one place. The game asks six questions about the climate of a place, and the
 * same few noises answer them again and again. An entry never changes, and all of them go away together with the place.
 */
public final class Place {
    /** A place that keeps its noises and has none yet. */
    public static final Place EMPTY = new Place(null, null, 0);
    private final Place others;
    private final Object noise;
    private final double value;

    private Place(Place others, Object noise, double value) {
        this.others = others;
        this.noise = noise;
        this.value = value;
    }

    /** Not a number when the place does not know this noise. */
    public static double find(Place known, Object noise) {
        for (Place place = known; place != null; place = place.others) if (place.noise == noise) return place.value;
        return Double.NaN;
    }

    /** Null is a place that keeps nothing. */
    public static Place with(Place known, double value, Object noise) { return known == null ? null : new Place(known, noise, value); }
}
