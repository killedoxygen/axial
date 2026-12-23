package axial.launchwrapper;

import java.io.File;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collection;
import java.util.Comparator;
import java.util.Iterator;
import java.util.List;
import java.util.ListIterator;
import java.util.Spliterator;
import java.util.function.Consumer;
import java.util.function.Predicate;
import java.util.function.UnaryOperator;
import net.minecraft.launchwrapper.ITweaker;
import net.minecraft.launchwrapper.Launch;
import net.minecraft.launchwrapper.LaunchClassLoader;

/**
 * Forge sorts the tweakers while LaunchWrapper walks through them, and Java 8 began to count that as a change of the
 * list. Forge now gets a view, whose sort only replaces elements.
 */
public final class Tweaks implements ITweaker {
    @SuppressWarnings("unchecked")
    public Tweaks() {
        Launch.blackboard.put("Tweaks", new View((ArrayList<ITweaker>) Launch.blackboard.get("Tweaks")));
    }

    @Override public void acceptOptions(List<String> arguments, File game, File assets, String profile) {}
    @Override public void injectIntoClassLoader(LaunchClassLoader loader) {}
    @Override public String getLaunchTarget() { return ""; }
    @Override public String[] getLaunchArguments() { return new String[0]; }

    /** Mods cast the list to the class that LaunchWrapper uses, so every method of that class leads to the original. */
    @SuppressWarnings("serial")
    private static final class View extends ArrayList<ITweaker> {
        private final ArrayList<ITweaker> list;

        View(ArrayList<ITweaker> list) {
            super(0);
            this.list = list;
        }

        @Override public void sort(Comparator<? super ITweaker> order) {
            ITweaker[] sorted = list.toArray(new ITweaker[0]);
            Arrays.sort(sorted, order);
            for (int i = 0; i < sorted.length; i++) list.set(i, sorted[i]);
        }

        @Override public int size() { return list.size(); }
        @Override public boolean isEmpty() { return list.isEmpty(); }
        @Override public boolean contains(Object tweaker) { return list.contains(tweaker); }
        @Override public int indexOf(Object tweaker) { return list.indexOf(tweaker); }
        @Override public int lastIndexOf(Object tweaker) { return list.lastIndexOf(tweaker); }
        @Override public ITweaker get(int index) { return list.get(index); }
        @Override public ITweaker set(int index, ITweaker tweaker) { return list.set(index, tweaker); }
        @Override public boolean add(ITweaker tweaker) { return list.add(tweaker); }
        @Override public void add(int index, ITweaker tweaker) { list.add(index, tweaker); }
        @Override public boolean addAll(Collection<? extends ITweaker> tweakers) { return list.addAll(tweakers); }
        @Override public boolean addAll(int index, Collection<? extends ITweaker> tweakers) { return list.addAll(index, tweakers); }
        @Override public ITweaker remove(int index) { return list.remove(index); }
        @Override public boolean remove(Object tweaker) { return list.remove(tweaker); }
        @Override public boolean removeAll(Collection<?> tweakers) { return list.removeAll(tweakers); }
        @Override public boolean retainAll(Collection<?> tweakers) { return list.retainAll(tweakers); }
        @Override public boolean removeIf(Predicate<? super ITweaker> filter) { return list.removeIf(filter); }
        @Override public void replaceAll(UnaryOperator<ITweaker> change) { list.replaceAll(change); }
        @Override public void clear() { list.clear(); }
        @Override public void ensureCapacity(int capacity) { list.ensureCapacity(capacity); }
        @Override public void trimToSize() { list.trimToSize(); }
        @Override public Iterator<ITweaker> iterator() { return list.iterator(); }
        @Override public ListIterator<ITweaker> listIterator() { return list.listIterator(); }
        @Override public ListIterator<ITweaker> listIterator(int index) { return list.listIterator(index); }
        @Override public List<ITweaker> subList(int from, int to) { return list.subList(from, to); }
        @Override public Spliterator<ITweaker> spliterator() { return list.spliterator(); }
        @Override public void forEach(Consumer<? super ITweaker> action) { list.forEach(action); }
        @Override public Object[] toArray() { return list.toArray(); }
        @Override public <T> T[] toArray(T[] target) { return list.toArray(target); }
        @Override public Object clone() { return list.clone(); }
    }
}
