package axial.runtime;

/** The mipmap calculation only asks for the 256 values of a byte. */
public final class Gamma {
    private static final double[] LINEAR = new double[256];
    static {
        for (int i = 0; i < LINEAR.length; i++) LINEAR[i] = Math.pow(i / 255f, 2.2);
    }

    public static double pow(double value, double exponent) {
        int i = (int) (value * 255 + 0.5);
        if (exponent == 2.2 && i >= 0 && i < LINEAR.length && value == i / 255f) return LINEAR[i];
        return Math.pow(value, exponent);
    }
}
