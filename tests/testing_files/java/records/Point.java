package com.example.knot.records;

/** A rectangle given by its sides. */
public record Point(double w, double h) implements Shape {
    @Override
    public double area() {
        return w * h;
    }
}
